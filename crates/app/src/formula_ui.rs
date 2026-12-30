// Copyright (C) 2026 Ilton Salvador
//
// This file is part of nestor.
//
// nestor is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// nestor is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with nestor.  If not, see <https://www.gnu.org/licenses/>.

//! Estado e componentes de UI para edição de fórmulas (autocompletar, assinatura, catálogo `fx` e ajuda `F1`).
//!
//! Centraliza a sessão de fórmula compartilhada entre a barra de endereço e o editor
//! inline da grade para que colorização, spans de autocompletar e clique em células
//! (`click-to-ref`) funcionem de forma idêntica (`docs/07-formulas.md`).

use crate::menu::{
    clamp_menu_pos, menu_section_label, menu_separator, menu_surface_frame, primary_green_button,
    secondary_button,
};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{CellAddress, FieldId, SheetId, TypeId};
use nestor_formulas::{
    completion_context, CompletionContext, CompletionItemKind, FormulaCompileError, FuncCategory,
    FuncMeta, HighlightedRef, FUNCTION_CATALOG,
};
use nestor_i18n::Locale;
use std::sync::Arc;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FormulaTarget {
    Column {
        type_id: TypeId,
        field_id: FieldId,
    },
    Cell {
        address: CellAddress,
        type_id: TypeId,
    },
}

impl FormulaTarget {
    #[must_use]
    pub fn context_type(self) -> TypeId {
        match self {
            Self::Column { type_id, .. } | Self::Cell { type_id, .. } => type_id,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FormulaEditSession {
    pub origin_sheet_id: SheetId,
    pub target: FormulaTarget,
    pub buffer: String,
    pub cursor_byte: usize,
    pub apply_whole_column: bool,
    pub keep_existing_as_overrides: bool,
    pub show_keep_overrides_option: bool,
    pub create_missing_children: bool,
    pub missing_children_count: usize,
    pub error: Option<FormulaCompileError>,
    pub request_focus: bool,
    pub set_cursor_to: Option<usize>,
    pub selected_completion: usize,
    pub completion_dismissed: bool,
    pub active_refs: Vec<HighlightedRef>,
}

#[derive(Clone, Debug)]
pub struct PendingFormulaRemoval {
    pub type_id: TypeId,
    pub field_id: FieldId,
    pub field_name: String,
}

#[derive(Clone, Debug)]
pub struct FxBrowserState {
    pub anchor_pos: egui::Pos2,
    pub search: String,
    pub category: Option<FuncCategory>,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub struct FormulaHelpState {
    pub func: &'static FuncMeta,
    pub anchor_pos: egui::Pos2,
    pub just_opened: bool,
}

#[must_use]
pub fn clamp_byte_to_char_boundary(s: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[must_use]
pub fn byte_idx_to_char_idx(s: &str, byte_idx: usize) -> usize {
    let clamped = clamp_byte_to_char_boundary(s, byte_idx);
    s[..clamped].chars().count()
}

#[must_use]
pub fn char_idx_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

/// Constrói `layouter` para colorir referências na barra de fórmula conforme a lista de `HighlightedRef`.
pub fn build_formula_layouter<'a>(
    pal: &'a Palette,
    refs: &'a [HighlightedRef],
    font_id: egui::FontId,
    base_color: egui::Color32,
) -> impl FnMut(&egui::Ui, &str, f32) -> Arc<egui::Galley> + 'a {
    move |ui: &egui::Ui, text: &str, _wrap_width: f32| {
        let mut job = egui::text::LayoutJob::default();
        let normal_fmt = egui::TextFormat::simple(font_id.clone(), base_color);

        let mut spans: Vec<(usize, usize, egui::Color32)> = refs
            .iter()
            .filter_map(|r| {
                let s = clamp_byte_to_char_boundary(text, r.span.start);
                let e = clamp_byte_to_char_boundary(text, r.span.end);
                (s < e).then(|| {
                    let col = pal.formula_ref_colors[r.color_index % pal.formula_ref_colors.len()];
                    (s, e, col)
                })
            })
            .collect();
        spans.sort_by_key(|(s, e, _)| (*s, *e));

        let mut cursor = 0usize;
        for (s, e, col) in spans {
            if s < cursor {
                continue;
            }
            if s > cursor {
                job.append(&text[cursor..s], 0.0, normal_fmt.clone());
            }
            let mut ref_fmt = egui::TextFormat::simple(font_id.clone(), col);
            ref_fmt.background = col.linear_multiply(0.12);
            job.append(&text[s..e], 0.0, ref_fmt);
            cursor = e;
        }
        if cursor < text.len() {
            job.append(&text[cursor..], 0.0, normal_fmt.clone());
        }
        if text.is_empty() {
            job.append("", 0.0, normal_fmt);
        }
        ui.fonts(|f| f.layout_job(job))
    }
}

pub fn apply_completion_item(
    session: &mut FormulaEditSession,
    ctx: &CompletionContext,
    item: &CompletionItemKind,
    locale: Locale,
) {
    let start = clamp_byte_to_char_boundary(&session.buffer, ctx.replace_span.start);
    let end = clamp_byte_to_char_boundary(&session.buffer, ctx.replace_span.end).max(start);

    let (insert, new_cursor_offset) = match item {
        CompletionItemKind::Function(meta) => {
            let txt = format!("{}(", meta.name_for_locale(locale));
            let len = txt.len();
            (txt, len)
        }
        CompletionItemKind::SameRowField { insert_text, .. }
        | CompletionItemKind::ScopedField { insert_text, .. }
        | CompletionItemKind::Collection { insert_text, .. } => {
            let len = insert_text.len();
            (insert_text.clone(), len)
        }
    };

    let mut updated = String::with_capacity(session.buffer.len() - (end - start) + insert.len());
    updated.push_str(&session.buffer[..start]);
    updated.push_str(&insert);
    updated.push_str(&session.buffer[end..]);
    let next_byte = start + new_cursor_offset;

    session.buffer = updated;
    session.cursor_byte = next_byte;
    session.set_cursor_to = Some(next_byte);
    session.request_focus = true;
    session.selected_completion = 0;
    session.completion_dismissed = !matches!(item, CompletionItemKind::Function(_));
}

pub fn draw_formula_completion_and_signature_popup(
    ctx: &egui::Context,
    app: &mut EditorApp,
    pal: &Palette,
    anchor_rect: egui::Rect,
) {
    let Some(session_snap) = app.formula_edit.clone() else {
        return;
    };
    let ui_locale = app.locale;
    let formula_locale = app.formula_locale();
    let comp = completion_context(
        &session_snap.buffer,
        session_snap.cursor_byte,
        session_snap.target.context_type(),
        &app.document.schema,
        formula_locale,
    );

    let show_items = !session_snap.completion_dismissed && !comp.items.is_empty();
    let show_sig = comp.active_func.is_some();
    if !show_items && !show_sig {
        return;
    }

    let t = app.t();
    let pos = clamp_menu_pos(
        ctx,
        egui::pos2(anchor_rect.left(), anchor_rect.bottom() + 2.0),
        420.0,
        280.0,
    );

    let mut chosen_item: Option<CompletionItemKind> = None;
    let mut help_func: Option<&'static FuncMeta> = None;

    egui::Area::new(egui::Id::new("formula_assist_popup"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_min_width(360.0);
                ui.set_max_width(460.0);

                if let Some((meta, arg_idx)) = comp.active_func {
                    ui.horizontal_wrapped(|ui| {
                        let sig = meta.signature_for_locale(ui_locale);
                        ui.label(
                            egui::RichText::new(sig)
                                .font(pal.fonts.mono_font())
                                .size(pal.fonts.small)
                                .strong()
                                .color(pal.accent),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "#{} • {}",
                                arg_idx + 1,
                                t.formulas.f1_hint
                            ))
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                        );
                        if ui
                            .small_button("?")
                            .on_hover_text(meta.description_for_locale(ui_locale))
                            .clicked()
                        {
                            help_func = Some(meta);
                        }
                    });
                    if show_items {
                        menu_separator(ui, pal);
                    }
                }

                if show_items {
                    let selected_idx = session_snap
                        .selected_completion
                        .min(comp.items.len().saturating_sub(1));
                    egui::ScrollArea::vertical()
                        .max_height(210.0)
                        .show(ui, |ui| {
                            for (idx, item) in comp.items.iter().enumerate() {
                                let is_sel = idx == selected_idx;
                                let (badge, label, detail) = match item {
                                    CompletionItemKind::Function(meta) => (
                                        "fx",
                                        meta.name_for_locale(ui_locale).to_string(),
                                        meta.description_for_locale(ui_locale).to_string(),
                                    ),
                                    CompletionItemKind::SameRowField { name, .. } => {
                                        ("[ ]", name.clone(), String::new())
                                    }
                                    CompletionItemKind::ScopedField { label, .. } => {
                                        ("↳", label.clone(), String::new())
                                    }
                                    CompletionItemKind::Collection { name, .. } => {
                                        ("{}", name.clone(), String::new())
                                    }
                                };
                                let row_h = 24.0;
                                let (r_rect, r_resp) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), row_h),
                                    egui::Sense::click(),
                                );
                                if is_sel {
                                    ui.painter().rect_filled(
                                        r_rect,
                                        egui::CornerRadius::same(4),
                                        pal.accent.linear_multiply(0.16),
                                    );
                                } else if r_resp.hovered() {
                                    ui.painter().rect_filled(
                                        r_rect,
                                        egui::CornerRadius::same(4),
                                        pal.accent_soft,
                                    );
                                }
                                ui.painter().text(
                                    egui::pos2(r_rect.left() + 8.0, r_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    badge,
                                    egui::FontId::monospace(pal.fonts.small),
                                    pal.accent,
                                );
                                ui.painter().text(
                                    egui::pos2(r_rect.left() + 34.0, r_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &label,
                                    egui::FontId::proportional(pal.fonts.body),
                                    pal.text_primary,
                                );
                                if !detail.is_empty() {
                                    let max_chars = 36;
                                    let short_detail = if detail.chars().count() > max_chars {
                                        let cut: String =
                                            detail.chars().take(max_chars - 1).collect();
                                        format!("{cut}…")
                                    } else {
                                        detail
                                    };
                                    ui.painter().text(
                                        egui::pos2(r_rect.right() - 8.0, r_rect.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        short_detail,
                                        egui::FontId::proportional(pal.fonts.small),
                                        pal.text_muted,
                                    );
                                }
                                if r_resp.clicked() {
                                    chosen_item = Some(item.clone());
                                }
                            }
                        });
                }
            });
        });

    if let Some(meta) = help_func {
        app.formula_help = Some(FormulaHelpState {
            func: meta,
            anchor_pos: egui::pos2(pos.x + 24.0, pos.y + 24.0),
            just_opened: true,
        });
    }

    if let Some(item) = chosen_item {
        if let Some(session) = app.formula_edit.as_mut() {
            apply_completion_item(session, &comp, &item, ui_locale);
        }
        app.revalidate_formula_edit();
    }
}

pub fn draw_fx_browser_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some(mut st) = app.fx_browser.take() else {
        return;
    };
    let ui_locale = app.locale;
    let t = app.t();
    let mut keep_open = true;
    let mut insert_func: Option<&'static FuncMeta> = None;
    let mut open_help: Option<&'static FuncMeta> = None;

    let pos = clamp_menu_pos(ctx, st.anchor_pos, 470.0, 440.0);
    let resp = egui::Area::new(egui::Id::new("fx_browser_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(456.0);
                menu_section_label(ui, &t.formulas.browser_title, pal);

                let search_resp = ui.add(
                    egui::TextEdit::singleline(&mut st.search)
                        .desired_width(ui.available_width())
                        .hint_text(&t.formulas.browser_search_hint),
                );
                if st.just_opened {
                    search_resp.request_focus();
                }

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let all_sel = st.category.is_none();
                    if ui
                        .selectable_label(all_sel, &t.formulas.browser_all_categories)
                        .clicked()
                    {
                        st.category = None;
                    }
                    for &cat in FuncCategory::all() {
                        let sel = st.category == Some(cat);
                        if ui
                            .selectable_label(sel, cat.label_for_locale(ui_locale))
                            .clicked()
                        {
                            st.category = Some(cat);
                        }
                    }
                });

                menu_separator(ui, pal);

                let q = st.search.trim().to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for meta in FUNCTION_CATALOG {
                            if let Some(cat) = st.category {
                                if meta.category != cat {
                                    continue;
                                }
                            }
                            let loc_name = meta.name_for_locale(ui_locale);
                            let desc = meta.description_for_locale(ui_locale);
                            if !q.is_empty()
                                && !loc_name.to_lowercase().contains(&q)
                                && !meta.canonical.to_lowercase().contains(&q)
                                && !desc.to_lowercase().contains(&q)
                            {
                                continue;
                            }

                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(345.0);
                                    ui.label(
                                        egui::RichText::new(meta.signature_for_locale(ui_locale))
                                            .font(pal.fonts.mono_font())
                                            .size(pal.fonts.small)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                    ui.label(
                                        egui::RichText::new(desc)
                                            .size(pal.fonts.small)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if primary_green_button(ui, &t.formulas.browser_insert, pal)
                                            .clicked()
                                        {
                                            insert_func = Some(meta);
                                        }
                                        if secondary_button(ui, "?", pal).clicked() {
                                            open_help = Some(meta);
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                        }
                    });
            });
        });

    if st.just_opened {
        st.just_opened = false;
    } else if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        || (ctx.input(|i| i.pointer.any_pressed())
            && !resp
                .response
                .rect
                .contains(ctx.input(|i| i.pointer.interact_pos().unwrap_or(egui::Pos2::ZERO))))
    {
        keep_open = false;
    }

    if let Some(meta) = open_help {
        app.formula_help = Some(FormulaHelpState {
            func: meta,
            anchor_pos: egui::pos2(pos.x + 28.0, pos.y + 40.0),
            just_opened: true,
        });
    }

    if let Some(meta) = insert_func {
        app.insert_function_into_formula(meta);
        keep_open = false;
    }

    if keep_open {
        app.fx_browser = Some(st);
    }
}

pub fn draw_formula_help_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some(mut st) = app.formula_help.take() else {
        return;
    };
    let ui_locale = app.locale;
    let t = app.t();
    let mut keep_open = true;

    let pos = clamp_menu_pos(ctx, st.anchor_pos, 410.0, 260.0);
    let resp = egui::Area::new(egui::Id::new("formula_help_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(396.0);
                menu_section_label(
                    ui,
                    &format!(
                        "{} — {}",
                        t.formulas.help_title,
                        st.func.name_for_locale(ui_locale)
                    ),
                    pal,
                );
                ui.label(
                    egui::RichText::new(st.func.signature_for_locale(ui_locale))
                        .font(pal.fonts.mono_font())
                        .size(pal.fonts.body)
                        .strong()
                        .color(pal.accent),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(st.func.description_for_locale(ui_locale))
                        .size(pal.fonts.body)
                        .color(pal.text_primary),
                );
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(&t.formulas.help_example_label)
                        .size(pal.fonts.small)
                        .color(pal.text_muted),
                );
                ui.label(
                    egui::RichText::new(st.func.example_for_locale(ui_locale))
                        .font(pal.fonts.mono_font())
                        .size(pal.fonts.small)
                        .color(pal.text_primary),
                );
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_green_button(ui, &t.dialogs.close_btn, pal).clicked() {
                        keep_open = false;
                    }
                });
            });
        });

    if st.just_opened {
        st.just_opened = false;
    } else if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        || (ctx.input(|i| i.pointer.any_pressed())
            && !resp
                .response
                .rect
                .contains(ctx.input(|i| i.pointer.interact_pos().unwrap_or(egui::Pos2::ZERO))))
    {
        keep_open = false;
    }

    if keep_open {
        app.formula_help = Some(st);
    }
}
