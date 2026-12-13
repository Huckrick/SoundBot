// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{Cursor, Seek, SeekFrom};

const STATE_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    component: String,
    controller: String,
}

impl State {
    pub fn size(&self) -> usize {
        self.component.len() + self.controller.len()
    }
}

use serde::Serialize;

struct Stream(Mutex<Cursor<Vec<u8>>>);
impl Class for Stream {
    type Interfaces = (IBStream,);
}

impl Stream {
    fn wrap(bytes: Vec<u8>) -> ComWrapper<Self> {
        ComWrapper::new(Self(Mutex::new(Cursor::new(bytes))))
    }
    fn decode(bytes: &str) -> Result<ComWrapper<Self>> {
        ensure!(
            bytes.len() <= STATE_LIMIT.div_ceil(3) * 4,
            "VST3 state exceeds the size limit"
        );
        Ok(Self::wrap(STANDARD.decode(bytes)?))
    }
    fn output() -> ComWrapper<Self> {
        Self::wrap(Vec::new())
    }
    fn contents(&self) -> String {
        self.0
            .lock()
            .map_or_else(|_| String::new(), |bytes| STANDARD.encode(bytes.get_ref()))
    }
}

impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, num_bytes: i32, read: *mut i32) -> tresult {
        if buffer.is_null() || num_bytes < 0 || num_bytes as usize > STATE_LIMIT {
            return kInvalidArgument;
        }
        let Ok(mut cursor) = self.0.lock() else {
            return kInternalError;
        };
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), num_bytes as usize) };
        let Ok(count) = cursor.read(bytes) else {
            return kInternalError;
        };
        if let Some(out) = unsafe { read.as_mut() } {
            *out = count as i32;
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, num_bytes: i32, written: *mut i32) -> tresult {
        if buffer.is_null() || num_bytes < 0 || num_bytes as usize > STATE_LIMIT {
            return kInvalidArgument;
        }
        let Ok(mut cursor) = self.0.lock() else {
            return kInternalError;
        };
        if cursor.position().saturating_add(num_bytes as u64) > STATE_LIMIT as u64 {
            return kInvalidArgument;
        }
        let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), num_bytes as usize) };
        let Ok(count) = cursor.write(bytes) else {
            return kInternalError;
        };
        if let Some(out) = unsafe { written.as_mut() } {
            *out = count as i32;
        }
        kResultOk
    }
    unsafe fn seek(&self, position: i64, mode: i32, result: *mut i64) -> tresult {
        let Ok(mut cursor) = self.0.lock() else {
            return kInternalError;
        };
        let candidate = match mode {
            0 => Some(position),
            1 => i64::try_from(cursor.position())
                .ok()
                .and_then(|value| value.checked_add(position)),
            2 => i64::try_from(cursor.get_ref().len())
                .ok()
                .and_then(|value| value.checked_add(position)),
            _ => None,
        };
        let Some(candidate) =
            candidate.filter(|candidate| (0..=STATE_LIMIT as i64).contains(candidate))
        else {
            return kInvalidArgument;
        };
        if cursor.seek(SeekFrom::Start(candidate as u64)).is_err() {
            return kInternalError;
        }
        if let Some(result) = unsafe { result.as_mut() } {
            *result = candidate;
        }
        kResultOk
    }
    unsafe fn tell(&self, position: *mut i64) -> tresult {
        let Ok(cursor) = self.0.lock() else {
            return kInternalError;
        };
        let Some(position) = (unsafe { position.as_mut() }) else {
            return kInvalidArgument;
        };
        *position = cursor.position() as i64;
        kResultOk
    }
}

impl Effect {
    pub(super) fn snapshot(&self) -> State {
        let component = Stream::output();
        let comp = component.as_com_ref::<IBStream>().unwrap();
        let audio = if unsafe { self.component.getState(comp.as_ptr()) } == kResultOk {
            component.contents()
        } else {
            String::new()
        };
        let controller = Stream::output();
        let ctrl = controller.as_com_ref::<IBStream>().unwrap();
        let edit =
            if self.controller.as_ref().is_some_and(
                |controller| unsafe { controller.getState(ctrl.as_ptr()) } == kResultOk,
            ) {
                controller.contents()
            } else {
                String::new()
            };
        State {
            component: audio,
            controller: edit,
        }
    }

    pub(super) fn restore(&self, state: &State) -> Result<()> {
        ensure!(
            state.size() <= STATE_LIMIT.div_ceil(3) * 4,
            "VST3 state exceeds the size limit"
        );
        if !state.component.is_empty() {
            let stream = Stream::decode(&state.component)?;
            let handle = stream.as_com_ref::<IBStream>().unwrap();
            result(
                unsafe { self.component.setState(handle.as_ptr()) },
                "restore processor state",
            )?;
            if let Some(controller) = self.controller.as_ref() {
                let stream = Stream::decode(&state.component)?;
                let handle = stream.as_com_ref::<IBStream>().unwrap();
                let _ = unsafe { controller.setComponentState(handle.as_ptr()) };
            }
        }
        if !state.controller.is_empty()
            && let Some(controller) = self.controller.as_ref()
        {
            let stream = Stream::decode(&state.controller)?;
            let handle = stream.as_com_ref::<IBStream>().unwrap();
            result(
                unsafe { controller.setState(handle.as_ptr()) },
                "restore editor state",
            )?;
        }
        Ok(())
    }
}
