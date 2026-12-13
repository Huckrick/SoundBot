// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

thread_local! { static CURRENT: RefCell<Option<Report>> = const { RefCell::new(None) }; }

type Plugins = BTreeMap<String, &'static str>;

#[derive(Clone, Default)]
pub(crate) struct Warnings(Arc<Mutex<VecDeque<(String, Plugins)>>>);

pub(crate) struct Report {
    warnings: Warnings,
    request: String,
}

impl Warnings {
    pub(crate) fn for_request(&self, request: String) -> Report {
        Report {
            warnings: self.clone(),
            request,
        }
    }

    pub(crate) fn take(&self, request: &str) -> Plugins {
        let mut entries = self.0.lock().unwrap_or_else(|failure| failure.into_inner());
        entries
            .iter()
            .position(|(id, _)| id == request)
            .and_then(|position| entries.remove(position))
            .map_or_else(Plugins::new, |(_, plugins)| plugins)
    }
}

pub(crate) fn scope<T>(report: Option<Report>, render: impl FnOnce() -> T) -> T {
    struct Restore(Option<Report>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.replace(self.0.take());
        }
    }
    let _restore = Restore(CURRENT.replace(report));
    render()
}

pub(crate) fn enabled() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

pub(crate) fn report(plugin: &str, error: &anyhow::Error) -> bool {
    CURRENT.with_borrow(|report| {
        let Some(report) = report else {
            return false;
        };
        eprintln!("VST3 preview bypassed {plugin}: {error:#}");
        let reason = if error.to_string().contains("timed out") {
            "VST3 插件响应超时"
        } else {
            "VST3 插件无法加载或处理音频，请检查兼容性"
        };
        let mut entries = report
            .warnings
            .0
            .lock()
            .unwrap_or_else(|failure| failure.into_inner());
        if let Some((_, plugins)) = entries.iter_mut().find(|(id, _)| id == &report.request) {
            plugins.entry(plugin.to_owned()).or_insert(reason);
        } else {
            if entries.len() >= 128 {
                entries.pop_front();
            }
            entries.push_back((
                report.request.clone(),
                BTreeMap::from([(plugin.to_owned(), reason)]),
            ));
        }
        true
    })
}
