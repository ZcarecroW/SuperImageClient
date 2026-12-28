//! Undo history as workspace snapshots.
//!
//! The workspace is small (a form, presets, snippets), so whole snapshots are simple and cheap.

use superimage_core::Workspace;

/// Undo steps kept; older ones are dropped.
const MAX_STEPS: usize = 200;

#[derive(Default)]
pub(crate) struct History {
    undo: Vec<(String, Workspace)>,
    redo: Vec<(String, Workspace)>,
    /// The workspace as it was when the open gesture began, with the gesture's label.
    gesture: Option<(String, Workspace)>,
}

impl History {
    /// Changes every step alike (what another program added is there before and after an undo).
    pub(crate) fn each(&mut self, mut change: impl FnMut(&mut Workspace)) {
        self.undo.iter_mut().chain(&mut self.redo).chain(&mut self.gesture).for_each(|(_, step)| change(step));
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The label of the step Undo would take back.
    pub(crate) fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(label, _)| label.as_str())
    }

    pub(crate) fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(label, _)| label.as_str())
    }

    pub(crate) fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    /// Records the workspace as it was before a change. Inside a gesture the gesture's start is
    /// its single step.
    pub(crate) fn record(&mut self, label: &str, before: Workspace) {
        if self.gesture.is_none() {
            self.push(label.to_owned(), before);
        }
    }

    fn push(&mut self, label: String, before: Workspace) {
        self.undo.push((label, before));
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn begin_gesture(&mut self, label: &str, current: &Workspace) {
        self.gesture = Some((label.to_owned(), current.clone()));
    }

    /// Ends the open gesture as one step; a gesture that changed nothing leaves none.
    pub(crate) fn commit_gesture(&mut self, current: &Workspace) {
        if let Some((label, start)) = self.gesture.take()
            && &start != current
        {
            self.push(label, start);
        }
    }

    /// Ends the open gesture and returns the workspace to restore.
    pub(crate) fn cancel_gesture(&mut self) -> Option<Workspace> {
        self.gesture.take().map(|(_, start)| start)
    }

    pub(crate) fn undo(&mut self, current: &Workspace) -> Option<Workspace> {
        let (label, previous) = self.undo.pop()?;
        self.redo.push((label, current.clone()));
        Some(previous)
    }

    pub(crate) fn redo(&mut self, current: &Workspace) -> Option<Workspace> {
        let (label, next) = self.redo.pop()?;
        self.undo.push((label, current.clone()));
        Some(next)
    }
}
