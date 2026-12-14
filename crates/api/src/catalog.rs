//! The list of callable commands ("tools"), generated from the command schemas, so MCP, HTTP and
//! the CLI always offer exactly what the code accepts.

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::app::AppCommand;
use crate::gallery::GalleryCommand;
use football_notes_core::command::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A document command (`core::Command`), undoable.
    Document,
    /// An app command: files, models, rendering.
    App,
    /// A gallery command: sets of frames.
    Gallery,
}

#[derive(Clone, Debug, Serialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    /// JSON Schema (draft 2020-12) of the arguments object.
    pub input_schema: Map<String, Value>,
    /// Never changes the project or writes files.
    pub read_only: bool,
    #[serde(skip)]
    pub source: Source,
}

const READ_ONLY: &[&str] = &["list_annotations", "get_annotation", "list_detections", "get_document", "project_info", "pixel_to_pitch", "pitch_to_pixel", "gallery_info", "match_info", "camera_info", "parse_roster", "list_fonts", "find_shot", "clip_info", "track_candidates"];

/// Every command, document commands first.
pub fn tools() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut out = split(schemars::schema_for!(AppCommand).to_value(), Source::App);
        out.extend(split(schemars::schema_for!(Command).to_value(), Source::Document));
        out.extend(split(schemars::schema_for!(GalleryCommand).to_value(), Source::Gallery));
        out
    })
}

pub fn find(name: &str) -> Option<&'static Tool> {
    tools().iter().find(|t| t.name == name)
}

/// One tool per variant of an internally tagged (`"command"`) enum schema.
fn split(root: Value, source: Source) -> Vec<Tool> {
    let defs = root.get("$defs").and_then(Value::as_object).cloned().unwrap_or_default();
    let variants = root.get("oneOf").and_then(Value::as_array).cloned().unwrap_or_default();
    variants
        .into_iter()
        .filter_map(|v| {
            let mut props = v.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
            let name = props.remove("command")?.get("const")?.as_str()?.to_string();
            let required: Vec<Value> = v.get("required").and_then(Value::as_array).into_iter().flatten().filter(|r| r.as_str() != Some("command")).cloned().collect();
            let mut schema = Map::new();
            schema.insert("type".into(), "object".into());
            let mut used = Map::new();
            collect_refs(&Value::Object(props.clone()), &defs, &mut used);
            schema.insert("properties".into(), Value::Object(props));
            if !required.is_empty() {
                schema.insert("required".into(), Value::Array(required));
            }
            if !used.is_empty() {
                schema.insert("$defs".into(), Value::Object(used));
            }
            let description = v.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
            Some(Tool { read_only: READ_ONLY.contains(&name.as_str()), name, description, input_schema: schema, source })
        })
        .collect()
}

/// Copies every definition `value` refers to (transitively) into `used`.
fn collect_refs(value: &Value, defs: &Map<String, Value>, used: &mut Map<String, Value>) {
    match value {
        Value::Object(m) => {
            if let Some(name) = m.get("$ref").and_then(Value::as_str).and_then(|r| r.strip_prefix("#/$defs/"))
                && !used.contains_key(name)
                && let Some(def) = defs.get(name)
            {
                used.insert(name.to_string(), def.clone());
                collect_refs(def, defs, used);
            }
            for v in m.values() {
                collect_refs(v, defs, used);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| collect_refs(v, defs, used)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_a_tool() {
        let names: Vec<&str> = tools().iter().map(|t| t.name.as_str()).collect();
        for want in [
            "new_project", "open_project", "save_project", "project_info", "calibrate", "detect_players", "render", "pixel_to_pitch", "pitch_to_pixel",
            "add_annotation", "update_annotation", "replace_annotation", "delete_annotation", "delete_annotations", "join_links", "fix_track", "remove_track_fix", "reorder_annotation", "clear_annotations", "set_calibration",
            "set_media", "set_pitch_size", "set_theme", "set_detections", "set_teams", "assign_player", "delete_detection", "clear_detections",
            "set_occlusion", "list_annotations", "get_annotation", "list_detections", "get_document", "undo", "redo", "update_annotations",
            "new_gallery", "open_gallery", "save_gallery", "gallery_info", "update_gallery", "add_entry", "remove_entry", "move_entry", "set_caption",
            "open_entry", "set_house_style", "apply_house_style", "copy_annotations", "process_entries", "export_gallery", "undo_gallery", "redo_gallery",
            "load_match", "match_info", "unlink_match", "parse_roster", "set_roster", "label_player", "export_web", "camera_info", "adjust_camera", "install_font", "list_fonts", "set_match", "set_label_template",
            "find_shot", "make_clip", "open_clip", "clip_frame", "clip_info", "follow_player", "export_clip", "track_candidates", "retrack_clip",
        ] {
            assert!(names.contains(&want), "{want} is missing");
        }
        assert_eq!(names.len(), 75,"a new command needs adding to this list: {names:?}");
        for t in tools() {
            assert!(!t.description.is_empty(), "{} has no description", t.name);
            assert!(!t.input_schema.contains_key("command") && !t.input_schema["properties"].as_object().unwrap().contains_key("command"));
        }
    }

    #[test]
    fn schemas_carry_their_definitions() {
        let add = find("add_annotation").unwrap();
        let defs = add.input_schema["$defs"].as_object().unwrap();
        for d in ["Annotation", "Arrow", "Style", "Color", "Label"] {
            assert!(defs.contains_key(d), "{d}");
        }
        assert!(!defs.contains_key("Detection"), "only what the tool refers to");
        assert!(!find("undo").unwrap().input_schema.contains_key("$defs"));
    }
}
