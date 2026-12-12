"""Shared request contracts for the local automation API and MCP tools."""

from __future__ import annotations

from typing import Annotated, Literal

from pydantic import BaseModel, ConfigDict, Field, field_validator, model_validator

from core.audio_contracts import Curve, EFFECT_PARAMETER_LIMITS, EQBandRequest, Gain, PanPosition, PanValue, Time

AssetId = Annotated[str, Field(min_length=1, max_length=64)]


class Request(BaseModel):
    model_config = ConfigDict(extra="forbid", allow_inf_nan=False)


class SearchRequest(Request):
    library_id: str = Field(min_length=1, max_length=128)
    query: str = Field(default="", max_length=300)
    folder: str | None = Field(default=None, max_length=32768)
    tag: str | None = Field(default=None, max_length=200)
    group: str | None = Field(default=None, max_length=128)
    ucs: str | None = Field(default=None, max_length=128)
    favorite: bool = False
    audio_format: str | None = Field(default=None, max_length=16)
    channels: int | None = Field(default=None, ge=1, le=32)
    min_duration: float | None = Field(default=None, ge=0, le=86400)
    max_duration: float | None = Field(default=None, ge=0, le=86400)
    limit: int = Field(default=20, ge=1, le=100)
    cursor: str | None = Field(default=None, max_length=2048)
    workflow_id: str | None = Field(default=None, pattern=r"^[a-f0-9]{32}$")
    audio_budget_seconds: float = Field(default=60, ge=1, le=3600)


class InspectRequest(Request):
    workflow_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    asset_ids: list[AssetId] = Field(min_length=1, max_length=20)


class PreviewClip(Request):
    asset_id: str | None = Field(default=None, max_length=64)
    result_id: str | None = Field(default=None, pattern=r"^[a-f0-9]{32}$")
    start: float = Field(default=0, ge=0, le=86400)
    duration: float = Field(default=6, gt=0, le=30)

    @model_validator(mode="after")
    def one_source(self):
        if bool(self.asset_id) == bool(self.result_id):
            raise ValueError("Choose one asset_id or result_id")
        return self


class PreviewRequest(Request):
    workflow_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    clips: list[PreviewClip] = Field(min_length=1, max_length=3)


class AutomationEQBand(EQBandRequest):
    model_config = ConfigDict(extra="forbid", allow_inf_nan=False)


class BuiltinEffect(Request):
    kind: Literal["normalize", "eq", "compressor", "reverb"]
    values: dict[str, Annotated[float, Field(allow_inf_nan=False)]] = Field(default_factory=dict, max_length=128,
        description="Supply every parameter listed by get_context.builtin_effect_parameters for this kind. For parametric EQ use bands and empty values.")
    bands: list[AutomationEQBand] = Field(default_factory=list, max_length=8)

    @model_validator(mode="after")
    def effect_parameters(self):
        if self.bands:
            if self.kind != "eq" or self.values:
                raise ValueError("EQ bands require kind=eq and empty values")
        else:
            ranges = EFFECT_PARAMETER_LIMITS[self.kind]
            if self.values.keys() != ranges.keys() or any(not low <= self.values[key] <= high for key, (low, high) in ranges.items()):
                raise ValueError(f"Supply parameters in these ranges: {ranges}")
        return self


class LibraryClip(Request):
    file_id: str = Field(min_length=1, max_length=64)
    start: Time = 0
    offset: Time = 0
    duration: Annotated[float, Field(gt=0, le=600, allow_inf_nan=False)]
    gain: Gain = 0
    fade_in: Time = 0
    fade_out: Time = 0
    fade_in_curve: Curve = "linear"
    fade_out_curve: Curve = "linear"
    pan: list[tuple[PanPosition, PanValue]] = Field(default_factory=list, max_length=32)
    effects: list[BuiltinEffect] = Field(default_factory=list, max_length=12)

    @field_validator("pan")
    @classmethod
    def ordered_pan(cls, points):
        if any(left[0] >= right[0] for left, right in zip(points, points[1:])):
            raise ValueError("Pan positions must be increasing and unique")
        return points


class LibraryTrack(Request):
    clips: list[LibraryClip] = Field(min_length=1, max_length=128)
    effects: list[BuiltinEffect] = Field(default_factory=list, max_length=12)
    gain: Gain = 0
    mute: bool = False
    solo: bool = False
    channels: Literal[1, 2] | None = None
    auto_crossfade: bool = False
    crossfade_curve: Curve = "linear"


class RenderRequest(Request):
    workflow_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    idempotency_key: str = Field(min_length=1, max_length=128)
    tracks: list[LibraryTrack] = Field(min_length=1, max_length=32)
    rate: int = Field(default=48000, ge=8000, le=384000)
    channels: Literal[1, 2] = 2
    bits: Literal[16, 24] = 24
    name: str = Field(default="SoundBot mix", min_length=1, max_length=120)

    @model_validator(mode="after")
    def clip_limit(self):
        if sum(len(track.clips) for track in self.tracks) > 128:
            raise ValueError("A mix supports at most 128 clips")
        return self


class ExportRequest(Request):
    workflow_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    result_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    directory_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    idempotency_key: str = Field(min_length=1, max_length=128)
    name: str = Field(default="SoundBot mix", min_length=1, max_length=120)


class PresentationRequest(Request):
    workflow_id: str = Field(pattern=r"^[a-f0-9]{32}$")
    asset_id: str | None = Field(default=None, max_length=64)
    result_id: str | None = Field(default=None, pattern=r"^[a-f0-9]{32}$")


class ClientRequest(Request):
    name: str = Field(default="Codex", min_length=1, max_length=80)
    library_ids: list[Annotated[str, Field(min_length=1, max_length=128)]] = Field(min_length=1, max_length=100)
    directories: list[Annotated[str, Field(min_length=1, max_length=32768)]] = Field(min_length=1, max_length=20)

    @field_validator("name")
    @classmethod
    def client_name(cls, value):
        if not value.strip():
            raise ValueError("Enter a client name")
        return value.strip()


class SettingsRequest(Request):
    enabled: bool


TOOL_REQUESTS = {
    "search_sounds": SearchRequest,
    "inspect_sounds": InspectRequest,
    "get_audio_previews": PreviewRequest,
    "render_mix": RenderRequest,
    "export_audio": ExportRequest,
    "show_in_soundbot": PresentationRequest,
}
