"""Lightweight audio parameter contracts shared by desktop and automation."""

from typing import Annotated, Literal

from pydantic import BaseModel, Field

Time = Annotated[float, Field(ge=0, le=86400, allow_inf_nan=False)]
Gain = Annotated[float, Field(ge=-96, le=24, allow_inf_nan=False)]
Curve = Literal["linear", "equal_power", "ease_in", "ease_out", "smooth"]
PanPosition = Annotated[float, Field(ge=0, le=1, allow_inf_nan=False)]
PanValue = Annotated[float, Field(ge=-1, le=1, allow_inf_nan=False)]

EFFECT_PARAMETER_LIMITS = {
    "normalize": {"target": (-24, -12), "peak": (-6, 0)},
    "eq": {"low": (-12, 12), "high": (-12, 12)},
    "compressor": {"threshold": (-48, 0), "ratio": (1, 12)},
    "reverb": {"mix": (0, 100), "size": (0, 100), "damping": (0, 100), "width": (0, 100)},
}


class EQBandRequest(BaseModel):
    shape: Literal["bell", "low_shelf", "high_shelf", "low_cut", "high_cut"]
    frequency: Annotated[float, Field(ge=20, le=20000)]
    gain: Annotated[float, Field(ge=-24, le=24)] = 0
    q: Annotated[float, Field(ge=0.1, le=18)] = 0.707
    enabled: bool = True
