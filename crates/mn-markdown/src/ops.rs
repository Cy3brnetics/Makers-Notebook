//! Edit operations sent by the kanban and outline views (shared by the
//! desktop app and the server).

use serde::Deserialize;

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum KanbanOp {
    MoveCard { from_col: usize, from_index: usize, to_col: usize, to_index: usize },
    AddCard { col: usize, text: String },
    EditCard { col: usize, index: usize, text: String },
    DeleteCard { col: usize, index: usize },
    AddColumn { title: String },
    RenameColumn { col: usize, title: String },
    MoveColumn { from: usize, to: usize },
    Toggle { line: usize, checked: bool },
}

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OutlineOp {
    Rename { line: usize, text: String },
    AddChild { parent: Option<usize>, text: String },
    Delete { line: usize },
    Move { line: usize, parent: Option<usize>, index: usize },
    Toggle { line: usize, checked: bool },
}

pub fn kanban_edit(text: &str, op: KanbanOp) -> Result<String, String> {
    use crate::kanban as k;
    match op {
        KanbanOp::MoveCard { from_col, from_index, to_col, to_index } => k::move_card(text, from_col, from_index, to_col, to_index),
        KanbanOp::AddCard { col, text: t } => k::add_card(text, col, &t),
        KanbanOp::EditCard { col, index, text: t } => k::edit_card(text, col, index, &t),
        KanbanOp::DeleteCard { col, index } => k::delete_card(text, col, index),
        KanbanOp::AddColumn { title } => k::add_column(text, &title),
        KanbanOp::RenameColumn { col, title } => k::rename_column(text, col, &title),
        KanbanOp::MoveColumn { from, to } => k::move_column(text, from, to),
        KanbanOp::Toggle { line, checked } => crate::set_checked(text, line, checked),
    }
    .map_err(|e| e.to_string())
}

pub fn outline_edit(text: &str, op: OutlineOp) -> Result<String, String> {
    use crate::outline as o;
    match op {
        OutlineOp::Rename { line, text: t } => o::rename(text, line, &t),
        OutlineOp::AddChild { parent, text: t } => o::add_child(text, parent, &t),
        OutlineOp::Delete { line } => o::delete(text, line),
        OutlineOp::Move { line, parent, index } => o::move_node(text, line, parent, index),
        OutlineOp::Toggle { line, checked } => crate::set_checked(text, line, checked),
    }
    .map_err(|e| e.to_string())
}
