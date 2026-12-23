use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ComposerActivationChanged {
    pub key: Key,
    pub active: bool,
}

impl EventEmitter<ComposerActivationChanged> for Desktop {}

#[derive(Default)]
struct Activity {
    hovered: bool,
    composing: bool,
    typing: Option<Task<()>>,
    active: bool,
}

#[derive(Default)]
pub(crate) struct ComposerActivity {
    entries: std::collections::HashMap<Key, Activity>,
}

impl ComposerActivity {
    pub(crate) fn is_active(&self, key: Key) -> bool {
        self.entries.get(&key).is_some_and(|state| state.active)
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    pub(crate) fn is_composing(&self, key: Key) -> bool {
        self.entries.get(&key).is_some_and(|state| state.composing)
    }

    pub(in crate::ui) fn hover(&mut self, key: Key, over: bool, cx: &mut Cx) {
        self.entries.entry(key).or_default().hovered = over;
        cx.notify();
    }

    pub(crate) fn composition(&mut self, key: Key, marked: bool, cx: &mut Cx) {
        self.entries.entry(key).or_default().composing = marked;
        cx.notify();
    }

    pub(crate) fn edited(&mut self, key: Key, cx: &mut Cx) {
        self.entries.entry(key).or_default().typing = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = view.update(cx, |s, cx| {
                if let Some(state) = s.composer_activity.entries.get_mut(&key) {
                    state.typing = None;
                    cx.notify();
                }
            });
        }));
    }

    // Resolve all causes together so switching pickers or committing IME text produces no false exit.
    pub(in crate::ui) fn sync(
        &mut self,
        visible: impl Fn(Key) -> bool,
        picker: Option<Key>,
        cx: &mut Cx,
    ) {
        if let Some(key) = picker {
            self.entries.entry(key).or_default();
        }
        self.entries.retain(|&key, state| {
            let active = visible(key)
                && (state.hovered
                    || state.composing
                    || state.typing.is_some()
                    || picker == Some(key));
            if state.active != active {
                state.active = active;
                cx.emit(ComposerActivationChanged { key, active });
            }
            active
        });
    }
}
