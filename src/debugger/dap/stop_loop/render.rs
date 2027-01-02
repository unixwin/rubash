//! Stack-frame, scope, variable rendering, and DAP response helpers for `DapStopLoop`.

use super::super::*;
use super::{array_display_value, is_identifier, DapStopLoop, PendingReply, VarRefKey};

impl<W: Write + 'static> DapStopLoop<W> {
    /// Build a `setVariable` write-back: an assignment in the
    /// design section 7.6 shape, evaluated explicitly so it
    /// travels the engine's real assignment path — attributes,
    /// namerefs, and the freshness mirrors stay coherent by
    /// construction, and a readonly refusal is the path's own
    /// answer, returned to the client as the error.
    pub(super) fn prepare_set_variable(
        &mut self,
        seq: i64,
        arguments: &Json,
    ) -> Result<(String, PendingReply), String> {
        let reference = arguments
            .get("variablesReference")
            .and_then(Json::as_i64)
            .ok_or("setVariable requires a variablesReference")?;
        let name = arguments
            .get("name")
            .and_then(Json::as_str)
            .ok_or("setVariable requires a name")?
            .to_string();
        let value = arguments
            .get("value")
            .and_then(Json::as_str)
            .ok_or("setVariable requires a string value")?
            .to_string();
        match self.var_refs.get(&reference) {
            Some(VarRefKey::Scope { .. }) => {
                if !is_identifier(&name) {
                    return Err(format!("'{name}' is not a variable name"));
                }
                Ok((
                    format!("{}={}", name, shell_single_quote(&value)),
                    PendingReply::SetVariable {
                        seq,
                        parent: name,
                        element: None,
                        sent_value: value,
                    },
                ))
            }
            Some(VarRefKey::ArrayOf(parent)) => {
                let parent = parent.clone();
                // The element's display name is its subscript:
                // `[3]` for an indexed element, the bare key
                // for an associative one.
                let subscript = if name.starts_with('[') && name.ends_with(']') {
                    name.clone()
                } else {
                    format!("[{name}]")
                };
                Ok((
                    format!("{}{}={}", parent, subscript, shell_single_quote(&value)),
                    PendingReply::SetVariable {
                        seq,
                        parent,
                        element: Some(name),
                        sent_value: value,
                    },
                ))
            }
            _ => Err("unknown variablesReference".to_string()),
        }
    }

    /// Render the snapshot's frames as DAP stack frames,
    /// allocating the frame ids `evaluate` and `scopes` key on.
    pub(super) fn render_frames(&mut self, session: &DebugSession) -> Vec<Json> {
        let Some(snapshot) = session.inspection() else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        for (index, frame) in snapshot.frames.iter().enumerate() {
            let id = self.next_frame_serial + index as i64;
            self.frame_ids.insert(id, index);
            let line: i64 = frame.line.parse().unwrap_or(1);
            let mut source = vec![("name", Json::from(source_name(&frame.source)))];
            if std::path::Path::new(&frame.source).is_file() {
                source.push(("path", Json::from(frame.source.clone())));
            }
            frames.push(Json::obj(vec![
                ("id", Json::Int(id)),
                ("name", Json::from(frame.function.clone())),
                (
                    "source",
                    Json::Object(
                        source
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect(),
                    ),
                ),
                ("line", Json::Int(if line < 1 { 1 } else { line })),
                ("column", Json::Int(1)),
            ]));
        }
        self.next_frame_serial += snapshot.frames.len() as i64;
        frames
    }

    /// The two scopes of one frame: its locals and the globals.
    pub(super) fn render_scopes(&mut self, arguments: &Json) -> Result<Vec<Json>, String> {
        let frame_id = arguments
            .get("frameId")
            .and_then(Json::as_i64)
            .ok_or("scopes requires a frameId")?;
        let frame = *self.frame_ids.get(&frame_id).ok_or("unknown frameId")?;
        let locals = self.alloc_ref(VarRefKey::Scope {
            frame,
            locals: true,
        });
        let globals = self.alloc_ref(VarRefKey::Scope {
            frame,
            locals: false,
        });
        Ok(vec![
            Json::obj(vec![
                ("name", Json::from("Locals")),
                ("variablesReference", Json::Int(locals)),
                ("expensive", Json::Bool(false)),
            ]),
            Json::obj(vec![
                ("name", Json::from("Globals")),
                ("variablesReference", Json::Int(globals)),
                ("expensive", Json::Bool(false)),
            ]),
        ])
    }

    /// Render one registry entry's children from the current
    /// snapshot.
    pub(super) fn render_variables(
        &mut self,
        session: &DebugSession,
        arguments: &Json,
    ) -> Result<Vec<Json>, String> {
        let reference = arguments
            .get("variablesReference")
            .and_then(Json::as_i64)
            .ok_or("variables requires a variablesReference")?;
        let key = self
            .var_refs
            .get(&reference)
            .ok_or("unknown variablesReference")?;
        let snapshot = session
            .inspection()
            .ok_or("no inspection snapshot at this stop")?;
        let mut rendered = Vec::new();
        match key {
            VarRefKey::Scope { frame, locals } => {
                let wanted = if *locals { Some(*frame) } else { None };
                let names: Vec<String> = snapshot
                    .variables
                    .iter()
                    .filter(|variable| variable.scope_depth == wanted)
                    .map(|variable| variable.name.clone())
                    .collect();
                for name in names {
                    if let Some(variable) = snapshot.variable(&name) {
                        rendered.push(self.render_variable(variable));
                    }
                }
            }
            VarRefKey::ArrayOf(parent) => {
                let parent = parent.clone();
                let Some(variable) = snapshot.variable(&parent) else {
                    return Ok(Vec::new());
                };
                match &variable.value {
                    VariableValue::Indexed(elements) => {
                        for (index, value) in elements {
                            rendered.push(Json::obj(vec![
                                ("name", Json::from(format!("[{index}]"))),
                                (
                                    "value",
                                    Json::from(crate::debugger::inspect::display_value(value)),
                                ),
                                ("evaluateName", Json::from(format!("${parent}[{index}]"))),
                                ("variablesReference", Json::Int(0)),
                            ]));
                        }
                    }
                    VariableValue::Associative(elements) => {
                        for (key, value) in elements {
                            rendered.push(Json::obj(vec![
                                ("name", Json::from(key.clone())),
                                (
                                    "value",
                                    Json::from(crate::debugger::inspect::display_value(value)),
                                ),
                                ("evaluateName", Json::from(format!("${parent}[{key}]"))),
                                ("variablesReference", Json::Int(0)),
                            ]));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(rendered)
    }

    /// One snapshot variable as a DAP `Variable`: arrays get a
    /// registry reference for their elements; everything else
    /// renders inline.
    pub(super) fn render_variable(&mut self, variable: &VariableSnapshot) -> Json {
        let (value, reference) = match &variable.value {
            VariableValue::Unset => (String::new(), 0),
            VariableValue::Scalar(text) => (crate::debugger::inspect::display_value(text), 0),
            VariableValue::Indexed(_) | VariableValue::Associative(_) => (
                array_display_value(variable),
                self.alloc_ref(VarRefKey::ArrayOf(variable.name.clone())),
            ),
        };
        Json::obj(vec![
            ("name", Json::from(variable.name.clone())),
            ("value", Json::from(value)),
            ("evaluateName", Json::from(format!("${}", variable.name))),
            ("variablesReference", Json::Int(reference)),
        ])
    }

    pub(super) fn respond(&mut self, seq: i64, command: &str, body: Option<Json>) {
        self.shared
            .borrow_mut()
            .transport
            .response(seq, command, true, body);
    }

    pub(super) fn fail(&mut self, seq: i64, command: &str, message: &str) {
        self.shared
            .borrow_mut()
            .transport
            .error_response(seq, command, message);
    }
}
