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

use super::*;

pub(super) fn sync_origin_first_checked(wiz: &mut ExcelImportWizardState) {
    if let Some(first_checked) = wiz.source_checked.iter().position(|&c| c) {
        wiz.selected_sheet_idx = first_checked;
        let first_info = &wiz.sources[first_checked];
        wiz.root_block_name = first_info
            .source
            .table_name
            .as_deref()
            .and_then(|t| t.strip_prefix("tb"))
            .unwrap_or(&first_info.source.display_name)
            .to_string();
        wiz.header_row_text = first_info.first_row_1based.to_string();
    }
    wiz.clear_origin_caches();
}

pub(super) fn draw_origin_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &EditorApp,
    ex: &ExcelStrings,
    fallback_col: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let selected_cnt = wiz.source_checked.iter().filter(|&&c| c).count();
    let total_cnt = wiz.sources.len();

    ui.add_enabled_ui(!wiz.origin_loading, |ui| {
        // Card 1: Árvore hierárquica de abas e tabelas
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(fmt1(&ex.multi_source_title, selected_cnt));
                ui.add_space(6.0);
                if wiz_small_action_button(ui, &ex.select_all_cols, wt).clicked() {
                    wiz.source_checked.fill(true);
                    sync_origin_first_checked(wiz);
                }
                if wiz_small_action_button(ui, &ex.deselect_all_cols, wt).clicked() {
                    wiz.source_checked.fill(false);
                    wiz.clear_origin_caches();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{selected_cnt}/{total_cnt}"),
                        selected_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });

            let mut sheet_groups: Vec<(Option<usize>, String, Vec<usize>)> = Vec::new();
            for (idx, info) in wiz.sources.iter().enumerate() {
                let sname = &info.source.sheet_name;
                let gpos = if let Some(p) = sheet_groups.iter().position(|(_, s, _)| s == sname) {
                    p
                } else {
                    sheet_groups.push((None, sname.clone(), Vec::new()));
                    sheet_groups.len() - 1
                };
                if info.source.kind == ExcelSourceKind::Sheet {
                    sheet_groups[gpos].0 = Some(idx);
                } else {
                    sheet_groups[gpos].2.push(idx);
                }
            }

            let mut nodes: Vec<RenderedTreeNode> = Vec::with_capacity(wiz.sources.len());
            let mut slot_counter = 0usize;
            let row_w = ui.available_width().max(340.0);

            for (sheet_idx_opt, sname, tbl_indices) in sheet_groups {
                let mut parent_slot: Option<usize> = None;
                if let Some(s_idx) = sheet_idx_opt {
                    let slot = slot_counter;
                    slot_counter += 1;
                    parent_slot = Some(slot);
                    let sheet_disp = wiz.sources[s_idx].source.display_name.clone();
                    let dims = format!(
                        "{} × {}",
                        wiz.sources[s_idx].used_rows, wiz.sources[s_idx].used_cols
                    );
                    let fr = egui::Frame::new()
                        .fill(wt.subtle_pill_bg)
                        .stroke(egui::Stroke::new(1.0_f32, wt.border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.set_width((row_w - 24.0).max(200.0));
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut wiz.source_checked[s_idx], "").changed() {
                                    sync_origin_first_checked(wiz);
                                }
                                draw_count_pill(ui, &ex.source_kind_sheet, false, wt, pal);
                                ui.label(
                                    egui::RichText::new(&sheet_disp)
                                        .strong()
                                        .color(wt.text_primary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        draw_count_pill(ui, &dims, false, wt, pal);
                                    },
                                );
                            })
                        });
                    nodes.push(RenderedTreeNode {
                        spec_idx: slot,
                        parent_spec_idx: None,
                        card_rect: fr.response.rect,
                        header_y: fr.response.rect.center().y,
                    });
                } else if !tbl_indices.is_empty() {
                    ui.label(
                        egui::RichText::new(&sname)
                            .size(pal.fonts.small)
                            .color(wt.text_muted)
                            .strong(),
                    );
                }

                for t_idx in tbl_indices {
                    let slot = slot_counter;
                    slot_counter += 1;
                    let tbl_disp = wiz.sources[t_idx].source.display_name.clone();
                    let dims = format!(
                        "{} × {}",
                        wiz.sources[t_idx].used_rows, wiz.sources[t_idx].used_cols
                    );
                    let indent = if parent_slot.is_some() { 32.0 } else { 0.0 };
                    let row_resp = ui.horizontal(|ui| {
                        if indent > 0.0 {
                            ui.add_space(indent);
                        }
                        let tbl_w = (row_w - indent - 24.0).max(200.0);
                        let fr = egui::Frame::new()
                            .fill(wt.surface_bg)
                            .stroke(egui::Stroke::new(1.0_f32, wt.border))
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                ui.set_width(tbl_w);
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut wiz.source_checked[t_idx], "").changed() {
                                        sync_origin_first_checked(wiz);
                                    }
                                    draw_source_mono_badge(ui, &tbl_disp, wt, pal);
                                    draw_count_pill(ui, &ex.source_kind_table, true, wt, pal);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_count_pill(ui, &dims, false, wt, pal);
                                        },
                                    );
                                });
                            });
                        fr.response.rect
                    });
                    let rect = row_resp.inner;
                    nodes.push(RenderedTreeNode {
                        spec_idx: slot,
                        parent_spec_idx: parent_slot,
                        card_rect: rect,
                        header_y: rect.center().y,
                    });
                }
            }
            paint_tree_connectors(ui.painter(), &nodes, wt.tree_line);
        });

        // Card 2: Cabeçalho e limpeza da planilha
        draw_wizard_card(ui, wt, |ui| {
            draw_section_label(ui, &ex.dirty_opts_label, wt);
            ui.horizontal_wrapped(|ui| {
                if wiz_checkbox_pill(ui, &mut wiz.has_header, &ex.has_header, wt, pal).changed() {
                    wiz.clear_origin_caches();
                }
                ui.add_enabled_ui(wiz.has_header, |ui| {
                    let prev_hdr = wiz.header_row_text.clone();
                    wiz_inline_prefixed_text_edit(
                        ui,
                        "xl_origin_hdr_row",
                        ex.header_row_label.trim_end_matches(':'),
                        &mut wiz.header_row_text,
                        185.0,
                        wt,
                        pal,
                    );
                    if wiz.header_row_text != prev_hdr {
                        wiz.clear_origin_caches();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.expand_merged_cells,
                    &ex.dirty_merged,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.merge_double_header,
                    &ex.dirty_double_header,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.ignore_total_rows,
                    &ex.dirty_totals,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.ignore_hidden_rows,
                    &ex.dirty_hidden,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.preserve_leading_zeros_text,
                    &ex.dirty_leading_zeros,
                    wt,
                    pal,
                );
            });
        });

        // Card 3: Perfis salvos / JSON portátil
        draw_wizard_card(ui, wt, |ui| {
            draw_section_label(ui, &ex.profile_load_label, wt);
            let cur_p = wiz.selected_profile_name.as_deref().unwrap_or("-");
            let saved_profiles = app.workbook_import_profiles.clone();
            let mut chosen_profile: Option<(String, ImportProfileConfig)> = None;
            ui.horizontal_wrapped(|ui| {
                wiz_dropdown(ui, "xl_saved_profile_pick", None, cur_p, 250.0, wt, |ui| {
                    for p in &saved_profiles {
                        if ui
                            .selectable_label(
                                wiz.selected_profile_name.as_deref() == Some(p.name.as_str()),
                                &p.name,
                            )
                            .clicked()
                        {
                            if let Ok(cfg) = import_profile_json(&p.config_json) {
                                chosen_profile = Some((p.name.clone(), cfg));
                            }
                            ui.memory_mut(|m| m.close_popup());
                        }
                    }
                });
                if wiz_small_action_button(ui, &ex.profile_import_json, wt).clicked() {
                    if let Some(jp) = app
                        .new_file_dialog()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    {
                        if let Ok(raw) = std::fs::read_to_string(&jp) {
                            match import_profile_json(&raw) {
                                Ok(cfg) => {
                                    let nm = jp
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&ex.default_profile_name)
                                        .to_string();
                                    chosen_profile = Some((nm, cfg));
                                }
                                Err(e) => wiz.error = Some(app.format_ie_error(&e)),
                            }
                        }
                    }
                }
            });
            if let Some((nm, cfg)) = chosen_profile {
                apply_profile_config_to_wizard(wiz, &app.document, &nm, &cfg, fallback_col, ex);
            }
            if let Some(rec_rep) = &wiz.reconcile_report {
                if !rec_rep.new_sheet_columns.is_empty()
                    || !rec_rep.missing_sheet_columns.is_empty()
                    || !rec_rep.missing_schema_targets.is_empty()
                {
                    draw_info_banner(
                        ui,
                        &fmt3(
                            &ex.profile_reconcile_summary,
                            rec_rep.new_sheet_columns.len(),
                            rec_rep.missing_sheet_columns.len(),
                            rec_rep.missing_schema_targets.len(),
                        ),
                        false,
                        wt,
                        pal,
                    );
                }
            }
        });
    });

    if wiz.origin_loading {
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(&ex.loading_sources).color(wt.text_muted));
            });
        });
    }
    if let Some(perr) = &wiz.preview_error {
        draw_info_banner(ui, perr, true, wt, pal);
    }
}

pub(super) fn draw_destination_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let is_multi_tree = wiz.is_multi() && wiz.mode != ExcelImportMode::Merge;
    if is_multi_tree {
        let mut new_root_idx: Option<usize> = None;
        let mut link_dirty = false;
        let tree_order = compute_multi_tree_order(&wiz.multi_specs);
        let viewport_w = ui.available_width().max(240.0);
        let max_indent = tree_order
            .iter()
            .map(|&(_, d, _)| (d.min(6) as f32) * 36.0)
            .fold(0.0_f32, f32::max);
        let min_card_w = 660.0_f32;
        let canvas_w = viewport_w.max(max_indent + min_card_w);

        ui.allocate_ui_with_layout(
            egui::vec2(canvas_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let mut rendered_nodes: Vec<RenderedTreeNode> =
                    Vec::with_capacity(tree_order.len());
                ui.spacing_mut().item_spacing.y = 12.0;

                for (spec_idx, depth, parent_opt) in tree_order {
                    let indent = (depth.min(6) as f32) * 36.0;
                    let card_w = (canvas_w - indent).max(min_card_w);
                    let is_root = matches!(wiz.multi_specs[spec_idx].role, MultiSourceRole::Root);
                    let card_resp = ui.horizontal(|ui| {
                        if indent > 0.0 {
                            ui.add_space(indent);
                        }
                        let card_ctx = SourceCardCtx {
                            card_w,
                            doc,
                            ex,
                            wt,
                            pal,
                        };
                        if is_root {
                            draw_root_source_card(
                                ui,
                                wiz,
                                spec_idx,
                                &card_ctx,
                                &mut new_root_idx,
                                &mut link_dirty,
                            )
                        } else {
                            draw_child_source_card(
                                ui,
                                wiz,
                                spec_idx,
                                &card_ctx,
                                &mut new_root_idx,
                                &mut link_dirty,
                            )
                        }
                    });
                    let (card_rect, header_y) = card_resp.inner;
                    rendered_nodes.push(RenderedTreeNode {
                        spec_idx,
                        parent_spec_idx: parent_opt,
                        card_rect,
                        header_y,
                    });
                }

                paint_tree_connectors(ui.painter(), &rendered_nodes, wt.tree_line);
            },
        );

        if let Some(nr) = new_root_idx {
            for (i, sp) in wiz.multi_specs.iter_mut().enumerate() {
                if i == nr {
                    sp.role = MultiSourceRole::Root;
                } else if matches!(sp.role, MultiSourceRole::Root) {
                    sp.role = MultiSourceRole::ChildOfImported {
                        parent_source_idx: nr,
                    };
                }
            }
            link_dirty = true;
        }
        if link_dirty {
            wiz.recompute_multi_link_summaries();
        }
        return;
    }

    let card_w = ui.available_width().clamp(520.0, 920.0);
    let badge = wiz
        .sources
        .get(wiz.selected_sheet_idx)
        .map(|s| {
            s.source
                .table_name
                .clone()
                .unwrap_or_else(|| s.source.display_name.clone())
        })
        .unwrap_or_default();

    match wiz.mode {
        ExcelImportMode::NewFile | ExcelImportMode::NewSheet => {
            draw_single_new_root_card(ui, wiz, card_w, ex, wt, pal);
        }
        ExcelImportMode::AppendCurrent => {
            draw_wizard_card(ui, wt, |ui| {
                // Camada 1: Origem + Bloco de destino + Selo de status
                let cur_label = wiz
                    .doc_block_options
                    .iter()
                    .find(|(tid, _)| *tid == wiz.target_type)
                    .map(|(_, l)| l.as_str())
                    .unwrap_or("-");
                let parent_opt = doc.schema.parent_of_type(wiz.target_type);
                let parent_rec_opt = parent_opt.and_then(|(ptid, _)| {
                    resolve_parent_for_child_block(doc, wiz.selected_grid_record, ptid)
                });
                let ready = parent_opt.is_none() || parent_rec_opt.is_some();

                ui.horizontal_wrapped(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    let mut next_tid: Option<TypeId> = None;
                    wiz_dropdown(
                        ui,
                        "xl_append_target_block",
                        Some(&ex.card_block_prefix),
                        cur_label,
                        280.0,
                        wt,
                        |ui| {
                            for (tid, path_lbl) in &wiz.doc_block_options {
                                if ui
                                    .selectable_label(wiz.target_type == *tid, path_lbl)
                                    .clicked()
                                {
                                    next_tid = Some(*tid);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        },
                    );
                    if let Some(tid) = next_tid {
                        wiz.target_type = tid;
                        wiz.append_mappings.clear();
                        wiz.dup_check_col_idx = None;
                        wiz.dup_check_count = 0;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(ui, if ready { "✓" } else { "!" }, ready, wt, pal);
                    });
                });

                // Camada 2: Posição de inserção em controle segmentado
                draw_section_label(ui, &ex.insert_pos_label, wt);
                let selected_same_block = wiz.selected_grid_record.filter(|&rid| {
                    doc.record(rid)
                        .is_some_and(|r| r.type_id == wiz.target_type)
                });
                if let Some(srid) = selected_same_block {
                    let mut pos_idx =
                        usize::from(matches!(wiz.position, InsertPosition::AfterRecord(_)));
                    wiz_segmented_tabs(
                        ui,
                        "xl_append_pos_tabs",
                        &[&ex.insert_at_end, &ex.insert_after_sel],
                        &mut pos_idx,
                        wt,
                        pal,
                    );
                    wiz.position = if pos_idx == 1 {
                        InsertPosition::AfterRecord(srid)
                    } else {
                        InsertPosition::EndOfBlock
                    };
                } else {
                    let mut pos_idx = 0usize;
                    wiz_segmented_tabs(
                        ui,
                        "xl_append_pos_tabs_single",
                        &[&ex.insert_at_end],
                        &mut pos_idx,
                        wt,
                        pal,
                    );
                    wiz.position = InsertPosition::EndOfBlock;
                }

                // Camada 3: Banner de pai selecionado ou aviso
                if let Some((parent_tid, _)) = parent_opt {
                    if let Some(pid) = parent_rec_opt {
                        let p_label = doc.readable_record_address(pid);
                        draw_info_banner(
                            ui,
                            &fmt1(&ex.under_selected_parent, p_label),
                            false,
                            wt,
                            pal,
                        );
                    } else {
                        let pname = doc
                            .schema
                            .type_def(parent_tid)
                            .map(|t| t.name.clone())
                            .unwrap_or_default();
                        draw_info_banner(ui, &fmt1(&ex.missing_parent_warn, pname), true, wt, pal);
                    }
                }
            });
        }
        ExcelImportMode::Merge => {
            wiz.refresh_doc_caches(doc);
            draw_wizard_card(ui, wt, |ui| {
                // Camada 1: Origem + Bloco de destino + Contagem de chaves
                let cur_label = wiz
                    .doc_block_options
                    .iter()
                    .find(|(tid, _)| *tid == wiz.target_type)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| "-".to_string());
                ui.horizontal_wrapped(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    let mut next_tid: Option<TypeId> = None;
                    wiz_dropdown(
                        ui,
                        "xl_merge_target_block",
                        Some(&ex.card_block_prefix),
                        &cur_label,
                        280.0,
                        wt,
                        |ui| {
                            for (tid, path_lbl) in &wiz.doc_block_options {
                                if ui
                                    .selectable_label(wiz.target_type == *tid, path_lbl)
                                    .clicked()
                                {
                                    next_tid = Some(*tid);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        },
                    );
                    if let Some(tid) = next_tid {
                        wiz.target_type = tid;
                        wiz.merge_cols.clear();
                        wiz.merge_keys.clear();
                        wiz.merge_keys_seeded = false;
                        wiz.clear_merge_preview();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let key_cnt = wiz.merge_keys.len();
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.keys_count_badge, key_cnt),
                            key_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                wiz.refresh_doc_caches(doc);

                // Camada 2: Chaves de correspondência como pílulas estilizadas
                let mut clear_preview = false;
                if let Some(prev) = &wiz.preview {
                    let target_fields = wiz
                        .cached_target_fields
                        .as_ref()
                        .map(|(_, v)| v.as_slice())
                        .unwrap_or(&[]);
                    draw_section_label(ui, &ex.match_keys_label, wt);
                    ui.horizontal_wrapped(|ui| {
                        for c in &prev.columns {
                            let active_pos = wiz
                                .merge_keys
                                .iter()
                                .position(|k| k.source_index == c.source_index);
                            let mut checked = active_pos.is_some();
                            if wiz_checkbox_pill(ui, &mut checked, &c.source_name, wt, pal)
                                .changed()
                            {
                                clear_preview = true;
                                if checked {
                                    let matched_fid =
                                        if c.source_name.trim().eq_ignore_ascii_case("uid") {
                                            None
                                        } else {
                                            target_fields
                                                .iter()
                                                .find(|(_, nm, _, _)| {
                                                    nm.eq_ignore_ascii_case(c.source_name.trim())
                                                })
                                                .map(|(fid, _, _, _)| *fid)
                                                .or_else(|| {
                                                    target_fields.first().map(|(fid, _, _, _)| *fid)
                                                })
                                        };
                                    wiz.merge_keys.push(MergeKeyColumn {
                                        source_index: c.source_index,
                                        target_field: matched_fid,
                                    });
                                } else if let Some(pi) = active_pos {
                                    wiz.merge_keys.remove(pi);
                                }
                            }
                            if let Some(pi) = active_pos {
                                if !c.source_name.trim().eq_ignore_ascii_case("uid") {
                                    let cur_tf = wiz.merge_keys[pi]
                                        .target_field
                                        .and_then(|fid| {
                                            target_fields
                                                .iter()
                                                .find(|(id, _, _, _)| *id == fid)
                                                .map(|(_, nm, _, _)| nm.as_str())
                                        })
                                        .unwrap_or(ex.match_key_uid.as_str());
                                    let mut next_tf = wiz.merge_keys[pi].target_field;
                                    wiz_dropdown(
                                        ui,
                                        ("mk_tf", pi),
                                        None,
                                        cur_tf,
                                        170.0,
                                        wt,
                                        |ui| {
                                            if ui
                                                .selectable_label(
                                                    next_tf.is_none(),
                                                    &ex.match_key_uid,
                                                )
                                                .clicked()
                                            {
                                                next_tf = None;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                            for (fid, nm, _, _) in target_fields {
                                                if ui
                                                    .selectable_label(next_tf == Some(*fid), nm)
                                                    .clicked()
                                                {
                                                    next_tf = Some(*fid);
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    if next_tf != wiz.merge_keys[pi].target_field {
                                        wiz.merge_keys[pi].target_field = next_tf;
                                        clear_preview = true;
                                    }
                                }
                            }
                        }
                    });
                }
                if clear_preview {
                    wiz.clear_merge_preview();
                }

                // Camada 3: 4 dropdowns de política alinhados em grade
                let inner_w = ui.available_width().max(480.0);
                let gap = 12.0_f32;
                let col_w = ((inner_w - gap * 3.0) / 4.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    // 1) Registros existentes
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_existing_label, wt);
                        let cur_lbl = match wiz.merge_existing_policy {
                            MergeExistingPolicy::OverwriteAll => &ex.merge_ex_overwrite_all,
                            MergeExistingPolicy::OverwriteNonEmpty => {
                                &ex.merge_ex_overwrite_non_empty
                            }
                            MergeExistingPolicy::FillEmptyOnly => &ex.merge_ex_fill_empty,
                            MergeExistingPolicy::DoNotChange => &ex.merge_ex_keep,
                        };
                        let mut next_pol = wiz.merge_existing_policy;
                        wiz_dropdown(ui, "xl_mg_existing_pol", None, cur_lbl, col_w, wt, |ui| {
                            for (pol, lbl) in [
                                (
                                    MergeExistingPolicy::OverwriteAll,
                                    &ex.merge_ex_overwrite_all,
                                ),
                                (
                                    MergeExistingPolicy::OverwriteNonEmpty,
                                    &ex.merge_ex_overwrite_non_empty,
                                ),
                                (MergeExistingPolicy::FillEmptyOnly, &ex.merge_ex_fill_empty),
                                (MergeExistingPolicy::DoNotChange, &ex.merge_ex_keep),
                            ] {
                                if ui
                                    .selectable_label(wiz.merge_existing_policy == pol, lbl)
                                    .clicked()
                                {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        if next_pol != wiz.merge_existing_policy {
                            wiz.merge_existing_policy = next_pol;
                            wiz.clear_merge_preview();
                        }
                    });

                    // 2) Registros novos
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_new_label, wt);
                        let cur_lbl = match wiz.merge_new_policy {
                            MergeNewPolicy::Create => &ex.merge_new_create,
                            MergeNewPolicy::Ignore => &ex.merge_new_ignore,
                        };
                        let mut next_pol = wiz.merge_new_policy;
                        wiz_dropdown(ui, "xl_mg_new_pol", None, cur_lbl, col_w, wt, |ui| {
                            for (pol, lbl) in [
                                (MergeNewPolicy::Create, &ex.merge_new_create),
                                (MergeNewPolicy::Ignore, &ex.merge_new_ignore),
                            ] {
                                if ui
                                    .selectable_label(wiz.merge_new_policy == pol, lbl)
                                    .clicked()
                                {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        if next_pol != wiz.merge_new_policy {
                            wiz.merge_new_policy = next_pol;
                            wiz.clear_merge_preview();
                        }
                    });

                    // 3) Ausentes na planilha
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_missing_label, wt);
                        let cur_lbl = match wiz.merge_missing_policy {
                            MergeMissingPolicy::Keep => &ex.merge_miss_keep,
                            MergeMissingPolicy::Delete => &ex.merge_miss_delete,
                        };
                        let mut next_pol = wiz.merge_missing_policy;
                        wiz_dropdown(ui, "xl_mg_miss_pol", None, cur_lbl, col_w, wt, |ui| {
                            for (pol, lbl) in [
                                (MergeMissingPolicy::Keep, &ex.merge_miss_keep),
                                (MergeMissingPolicy::Delete, &ex.merge_miss_delete),
                            ] {
                                if ui
                                    .selectable_label(wiz.merge_missing_policy == pol, lbl)
                                    .clicked()
                                {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        if next_pol != wiz.merge_missing_policy {
                            wiz.merge_missing_policy = next_pol;
                            if next_pol == MergeMissingPolicy::Delete {
                                wiz.create_backup = true;
                                wiz.merge_delete_confirmed = false;
                            }
                            wiz.clear_merge_preview();
                        }
                    });

                    // 4) Política de erros
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.error_policy_label, wt);
                        let cur_lbl = match wiz.error_policy {
                            ImportErrorPolicy::AbortAll => &ex.err_pol_abort,
                            ImportErrorPolicy::ImportValidOnly => &ex.err_pol_valid,
                        };
                        let mut next_pol = wiz.error_policy;
                        wiz_dropdown(ui, "xl_mg_err_pol", None, cur_lbl, col_w, wt, |ui| {
                            for (pol, lbl) in [
                                (ImportErrorPolicy::AbortAll, &ex.err_pol_abort),
                                (ImportErrorPolicy::ImportValidOnly, &ex.err_pol_valid),
                            ] {
                                if ui.selectable_label(wiz.error_policy == pol, lbl).clicked() {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        wiz.error_policy = next_pol;
                    });
                });

                // Camada 4: Backup automático
                let force_bak = wiz.merge_missing_policy == MergeMissingPolicy::Delete;
                if force_bak {
                    wiz.create_backup = true;
                }
                ui.add_enabled_ui(!force_bak, |ui| {
                    wiz_checkbox_pill(ui, &mut wiz.create_backup, &ex.auto_backup_check, wt, pal);
                });
            });
        }
    }
}

pub(super) fn draw_columns_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    draw_wizard_card(ui, wt, |ui| match (wiz.is_multi(), wiz.mode) {
        (_, ExcelImportMode::Merge) => {
            let target_fields = wiz
                .cached_target_fields
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let active_cnt = wiz.merge_cols.iter().filter(|c| c.include).count();
            ui.horizontal(|ui| {
                ui.strong(ex.col_type.as_str());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{active_cnt}/{}", wiz.merge_cols.len()),
                        active_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });
            draw_table_header_strip(
                ui,
                &[
                    (&ex.import_check, 58.0),
                    (&ex.allow_update_col, 68.0),
                    (&ex.source_col, 210.0),
                    (&ex.action_col, 230.0),
                    (&ex.col_type, 165.0),
                ],
                wt,
            );
            for (ci, col) in wiz.merge_cols.iter_mut().enumerate() {
                let is_key = wiz
                    .merge_keys
                    .iter()
                    .any(|k| k.source_index == col.source_index);
                let row_bg = if ci % 2 == 1 {
                    wt.subtle_pill_bg
                } else {
                    wt.surface_bg
                };
                egui::Frame::new()
                    .fill(row_bg)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.allocate_ui(egui::vec2(58.0, 30.0), |ui| {
                                ui.add_enabled(!is_key, egui::Checkbox::new(&mut col.include, ""));
                            });
                            ui.allocate_ui(egui::vec2(68.0, 30.0), |ui| {
                                ui.add_enabled(
                                    col.include,
                                    egui::Checkbox::new(&mut col.allow_update, ""),
                                );
                            });
                            ui.allocate_ui(egui::vec2(210.0, 30.0), |ui| {
                                ui.horizontal(|ui| {
                                    draw_source_mono_badge(ui, &col.source_name, wt, pal);
                                    if is_key {
                                        draw_count_pill(ui, "🔑", true, wt, pal);
                                    }
                                });
                            });
                            ui.add_enabled_ui(col.include, |ui| {
                                let act_lbl = match col.action {
                                    AppendColumnAction::MapToExisting(fid) => target_fields
                                        .iter()
                                        .find(|(id, _, _, _)| *id == fid)
                                        .map(|(_, n, _, _)| n.clone())
                                        .unwrap_or_else(|| ex.action_create_new.clone()),
                                    AppendColumnAction::CreateNewColumn => {
                                        ex.action_create_new.clone()
                                    }
                                    AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                };
                                let mut next_act = col.action;
                                wiz_dropdown(
                                    ui,
                                    ("xl_mg_act", ci),
                                    None,
                                    &act_lbl,
                                    230.0,
                                    wt,
                                    |ui| {
                                        for (fid, nm, _, _) in &target_fields {
                                            if ui
                                                .selectable_label(
                                                    next_act
                                                        == AppendColumnAction::MapToExisting(*fid),
                                                    nm,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::MapToExisting(*fid);
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::CreateNewColumn,
                                                &ex.action_create_new,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::CreateNewColumn;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::Ignore,
                                                &ex.action_ignore,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::Ignore;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    },
                                );
                                col.action = next_act;
                            });
                            if let AppendColumnAction::MapToExisting(fid) = col.action {
                                let is_c = target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c);
                                if is_c && col.include {
                                    let pol_lbl = match col.formula_policy {
                                        FormulaImportPolicy::KeepFormula => &ex.formula_keep,
                                        FormulaImportPolicy::ReplaceWithValue => {
                                            &ex.formula_replace
                                        }
                                    };
                                    let mut next_fpol = col.formula_policy;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mg_f", ci),
                                        None,
                                        pol_lbl,
                                        165.0,
                                        wt,
                                        |ui| {
                                            for (pol, lbl) in [
                                                (
                                                    FormulaImportPolicy::KeepFormula,
                                                    &ex.formula_keep,
                                                ),
                                                (
                                                    FormulaImportPolicy::ReplaceWithValue,
                                                    &ex.formula_replace,
                                                ),
                                            ] {
                                                if ui
                                                    .selectable_label(next_fpol == pol, lbl)
                                                    .clicked()
                                                {
                                                    next_fpol = pol;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.formula_policy = next_fpol;
                                } else {
                                    ui.allocate_ui(egui::vec2(165.0, 30.0), |ui| {
                                        ui.label(egui::RichText::new("—").color(wt.text_muted));
                                    });
                                }
                            } else {
                                ui.allocate_ui(egui::vec2(165.0, 30.0), |ui| {
                                    ui.label(egui::RichText::new("—").color(wt.text_muted));
                                });
                            }
                        });
                    });
            }
        }
        (true, ExcelImportMode::NewFile | ExcelImportMode::NewSheet) => {
            let tab = wiz
                .active_multi_col_tab
                .min(wiz.multi_specs.len().saturating_sub(1));
            let mut updated_name: Option<(usize, String)> = None;
            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                let link_idx = if matches!(sp.role, MultiSourceRole::ChildOfImported { .. })
                    && !sp.keep_unmatched_link_as_data
                {
                    sp.link_source_col_idx
                } else {
                    None
                };
                let active_cnt = sp
                    .columns
                    .iter()
                    .filter(|c| c.include && link_idx != Some(c.source_index))
                    .count();
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &sp.source.display_name, wt, pal);
                    ui.label(
                        egui::RichText::new(&sp.block_name)
                            .strong()
                            .color(wt.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &format!("{active_cnt}/{}", sp.columns.len()),
                            active_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.import_check, 62.0),
                        (&ex.source_col, 220.0),
                        (&ex.target_col, 230.0),
                        (&ex.col_type, 180.0),
                    ],
                    wt,
                );
                for (ci, col) in sp.columns.iter_mut().enumerate() {
                    let is_link = link_idx == Some(col.source_index);
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                    ui.add_enabled(
                                        !is_link,
                                        egui::Checkbox::new(&mut col.include, ""),
                                    );
                                });
                                ui.allocate_ui(egui::vec2(220.0, 30.0), |ui| {
                                    let src_lbl = if col.source_name.trim().is_empty() {
                                        format!("({})", col.source_index + 1)
                                    } else {
                                        col.source_name.clone()
                                    };
                                    ui.horizontal(|ui| {
                                        draw_source_mono_badge(ui, &src_lbl, wt, pal);
                                        if is_link {
                                            draw_count_pill(ui, "🔗", true, wt, pal);
                                        }
                                    });
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    if wiz_styled_text_input(
                                        ui,
                                        ("xl_mcol_name_in", tab, ci),
                                        &mut col.target_name,
                                        230.0,
                                        wt,
                                    )
                                    .changed()
                                    {
                                        updated_name = Some((ci, col.target_name.clone()));
                                    }
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    let mut next_ch = col.choice;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mcol_type", tab, ci),
                                        None,
                                        type_choice_label(col.choice, ex),
                                        180.0,
                                        wt,
                                        |ui| {
                                            for &choice in ExcelColumnTypeChoice::all() {
                                                if ui
                                                    .selectable_label(
                                                        next_ch == choice,
                                                        type_choice_label(choice, ex),
                                                    )
                                                    .clicked()
                                                {
                                                    next_ch = choice;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.choice = next_ch;
                                });
                            });
                        });
                }
            }
            if let Some((ci, nm)) = updated_name {
                if let Some(opt) = wiz
                    .multi_col_options
                    .get_mut(tab)
                    .and_then(|v| v.get_mut(ci))
                {
                    opt.1 = nm;
                }
            }
        }
        (true, ExcelImportMode::AppendCurrent) => {
            let tab = wiz
                .active_multi_col_tab
                .min(wiz.multi_specs.len().saturating_sub(1));
            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                let target_tid = sp.existing_target_type.unwrap_or(doc.schema.root_type);
                let target_fields: Vec<(FieldId, String)> = doc
                    .schema
                    .type_def(target_tid)
                    .map(|td| td.scalar_fields().map(|f| (f.id, f.name.clone())).collect())
                    .unwrap_or_default();
                let link_idx = sp.link_source_col_idx;
                let active_cnt = sp
                    .append_columns
                    .iter()
                    .filter(|c| c.include && link_idx != Some(c.source_index))
                    .count();
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &sp.source.display_name, wt, pal);
                    ui.label(
                        egui::RichText::new(&sp.block_name)
                            .strong()
                            .color(wt.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &format!("{active_cnt}/{}", sp.append_columns.len()),
                            active_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.import_check, 62.0),
                        (&ex.source_col, 260.0),
                        (&ex.action_col, 280.0),
                    ],
                    wt,
                );
                for (ci, col) in sp.append_columns.iter_mut().enumerate() {
                    let is_link = link_idx == Some(col.source_index);
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                    ui.add_enabled(
                                        !is_link,
                                        egui::Checkbox::new(&mut col.include, ""),
                                    );
                                });
                                ui.allocate_ui(egui::vec2(260.0, 30.0), |ui| {
                                    ui.horizontal(|ui| {
                                        draw_source_mono_badge(ui, &col.source_name, wt, pal);
                                        if is_link {
                                            draw_count_pill(ui, "🔗", true, wt, pal);
                                        }
                                    });
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    let lbl = match col.action {
                                        AppendColumnAction::MapToExisting(fid) => target_fields
                                            .iter()
                                            .find(|(id, _)| *id == fid)
                                            .map(|(_, n)| n.clone())
                                            .unwrap_or_else(|| ex.action_create_new.clone()),
                                        AppendColumnAction::CreateNewColumn => {
                                            ex.action_create_new.clone()
                                        }
                                        AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                    };
                                    let mut next_act = col.action;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mact", tab, ci),
                                        None,
                                        &lbl,
                                        280.0,
                                        wt,
                                        |ui| {
                                            for (fid, nm) in &target_fields {
                                                if ui
                                                    .selectable_label(
                                                        next_act
                                                            == AppendColumnAction::MapToExisting(
                                                                *fid,
                                                            ),
                                                        nm,
                                                    )
                                                    .clicked()
                                                {
                                                    next_act =
                                                        AppendColumnAction::MapToExisting(*fid);
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                            if ui
                                                .selectable_label(
                                                    next_act == AppendColumnAction::CreateNewColumn,
                                                    &ex.action_create_new,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::CreateNewColumn;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                            if ui
                                                .selectable_label(
                                                    next_act == AppendColumnAction::Ignore,
                                                    &ex.action_ignore,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::Ignore;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        },
                                    );
                                    col.action = next_act;
                                });
                            });
                        });
                }
            }
        }
        (false, ExcelImportMode::NewFile | ExcelImportMode::NewSheet) => {
            if let Some(prev) = &mut wiz.preview {
                ui.horizontal(|ui| {
                    ui.strong(wiz.root_block_name.as_str());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.cols_count_badge, prev.columns.len()),
                            true,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.source_col, 240.0),
                        (&ex.target_col, 250.0),
                        (&ex.col_type, 200.0),
                    ],
                    wt,
                );
                for (ci, col) in prev.columns.iter_mut().enumerate() {
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(240.0, 30.0), |ui| {
                                    let lbl = if col.source_name.trim().is_empty() {
                                        format!("({})", col.source_index + 1)
                                    } else {
                                        col.source_name.clone()
                                    };
                                    draw_source_mono_badge(ui, &lbl, wt, pal);
                                });
                                wiz_styled_text_input(
                                    ui,
                                    ("xl_scol_name_in", ci),
                                    &mut col.target_name,
                                    250.0,
                                    wt,
                                );
                                let mut next_ch = col.choice;
                                wiz_dropdown(
                                    ui,
                                    ("xl_col_type", ci),
                                    None,
                                    type_choice_label(col.choice, ex),
                                    200.0,
                                    wt,
                                    |ui| {
                                        for &choice in ExcelColumnTypeChoice::all() {
                                            if ui
                                                .selectable_label(
                                                    next_ch == choice,
                                                    type_choice_label(choice, ex),
                                                )
                                                .clicked()
                                            {
                                                next_ch = choice;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                                col.choice = next_ch;
                            });
                        });
                }
            }
        }
        (false, ExcelImportMode::AppendCurrent) => {
            let target_fields = wiz
                .cached_target_fields
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let active_cnt = wiz.append_mappings.iter().filter(|c| c.include).count();
            ui.horizontal_wrapped(|ui| {
                if wiz_small_action_button(ui, &ex.select_all_cols, wt).clicked() {
                    for c in &mut wiz.append_mappings {
                        c.include = true;
                        if c.action == AppendColumnAction::Ignore {
                            c.action = AppendColumnAction::CreateNewColumn;
                        }
                    }
                }
                if wiz_small_action_button(ui, &ex.deselect_all_cols, wt).clicked() {
                    for c in &mut wiz.append_mappings {
                        c.include = false;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{active_cnt}/{}", wiz.append_mappings.len()),
                        active_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });
            let formula_col_count = wiz
                .append_mappings
                .iter()
                .filter(|c| {
                    c.include
                        && matches!(
                            c.action,
                            AppendColumnAction::MapToExisting(fid)
                                if target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c)
                        )
                })
                .count();
            if formula_col_count > 0 {
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.replace_all_formulas,
                    &fmt1(&ex.replace_all_formulas, formula_col_count),
                    wt,
                    pal,
                );
            }
            draw_table_header_strip(
                ui,
                &[
                    (&ex.import_check, 62.0),
                    (&ex.source_col, 220.0),
                    (&ex.action_col, 240.0),
                    (&ex.col_type, 180.0),
                ],
                wt,
            );
            for (ci, col) in wiz.append_mappings.iter_mut().enumerate() {
                let row_bg = if ci % 2 == 1 {
                    wt.subtle_pill_bg
                } else {
                    wt.surface_bg
                };
                egui::Frame::new()
                    .fill(row_bg)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                ui.checkbox(&mut col.include, "");
                            });
                            ui.allocate_ui(egui::vec2(220.0, 30.0), |ui| {
                                let lbl = if col.source_name.trim().is_empty() {
                                    format!("({})", col.source_index + 1)
                                } else {
                                    col.source_name.clone()
                                };
                                draw_source_mono_badge(ui, &lbl, wt, pal);
                            });
                            ui.add_enabled_ui(col.include, |ui| {
                                let cur_action_lbl = match col.action {
                                    AppendColumnAction::MapToExisting(fid) => target_fields
                                        .iter()
                                        .find(|(id, _, _, _)| *id == fid)
                                        .map(|(_, nm, is_c, is_m)| {
                                            if *is_c {
                                                format!("{nm} [{}]", ex.formula_col_badge)
                                            } else if *is_m {
                                                format!("{nm} [{}]", ex.mixed_col_badge)
                                            } else {
                                                nm.clone()
                                            }
                                        })
                                        .unwrap_or_else(|| ex.action_create_new.clone()),
                                    AppendColumnAction::CreateNewColumn => {
                                        ex.action_create_new.clone()
                                    }
                                    AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                };
                                let mut next_act = col.action;
                                wiz_dropdown(
                                    ui,
                                    ("xl_act", ci),
                                    None,
                                    &cur_action_lbl,
                                    240.0,
                                    wt,
                                    |ui| {
                                        for (fid, nm, is_c, is_m) in &target_fields {
                                            let lbl = if *is_c {
                                                format!("{nm} [{}]", ex.formula_col_badge)
                                            } else if *is_m {
                                                format!("{nm} [{}]", ex.mixed_col_badge)
                                            } else {
                                                nm.clone()
                                            };
                                            if ui
                                                .selectable_label(
                                                    next_act
                                                        == AppendColumnAction::MapToExisting(*fid),
                                                    lbl,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::MapToExisting(*fid);
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::CreateNewColumn,
                                                &ex.action_create_new,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::CreateNewColumn;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::Ignore,
                                                &ex.action_ignore,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::Ignore;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    },
                                );
                                col.action = next_act;
                            });

                            if let AppendColumnAction::MapToExisting(fid) = col.action {
                                let is_c = target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c);
                                if is_c && col.include && !wiz.replace_all_formulas {
                                    let pol_lbl = match col.formula_policy {
                                        FormulaImportPolicy::KeepFormula => &ex.formula_keep,
                                        FormulaImportPolicy::ReplaceWithValue => {
                                            &ex.formula_replace
                                        }
                                    };
                                    let mut next_fpol = col.formula_policy;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_fpol", ci),
                                        None,
                                        pol_lbl,
                                        180.0,
                                        wt,
                                        |ui| {
                                            for (pol, lbl) in [
                                                (
                                                    FormulaImportPolicy::KeepFormula,
                                                    &ex.formula_keep,
                                                ),
                                                (
                                                    FormulaImportPolicy::ReplaceWithValue,
                                                    &ex.formula_replace,
                                                ),
                                            ] {
                                                if ui
                                                    .selectable_label(next_fpol == pol, lbl)
                                                    .clicked()
                                                {
                                                    next_fpol = pol;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.formula_policy = next_fpol;
                                } else {
                                    ui.allocate_ui(egui::vec2(180.0, 30.0), |ui| {
                                        ui.label(egui::RichText::new("—").color(wt.text_muted));
                                    });
                                }
                            } else if col.include
                                && col.action == AppendColumnAction::CreateNewColumn
                            {
                                let mut next_ch = col.choice;
                                wiz_dropdown(
                                    ui,
                                    ("xl_ntype", ci),
                                    None,
                                    type_choice_label(col.choice, ex),
                                    180.0,
                                    wt,
                                    |ui| {
                                        for &choice in ExcelColumnTypeChoice::all() {
                                            if ui
                                                .selectable_label(
                                                    next_ch == choice,
                                                    type_choice_label(choice, ex),
                                                )
                                                .clicked()
                                            {
                                                next_ch = choice;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                                col.choice = next_ch;
                            } else {
                                ui.allocate_ui(egui::vec2(180.0, 30.0), |ui| {
                                    ui.label(egui::RichText::new("—").color(wt.text_muted));
                                });
                            }
                        });
                    });
            }
        }
    });
}

pub(super) fn draw_preview_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &mut EditorApp,
    ex: &ExcelStrings,
    has_dirty: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if wiz.is_multi() && wiz.mode != ExcelImportMode::Merge && !wiz.multi_specs.is_empty() {
        let root_cnt = wiz
            .multi_specs
            .iter()
            .filter(|s| matches!(s.role, MultiSourceRole::Root))
            .count();
        let child_cnt = wiz.multi_specs.len().saturating_sub(root_cnt);
        let tree_order = compute_multi_tree_order(&wiz.multi_specs);

        // Card 1: Resumo visual da árvore hierárquica
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal(|ui| {
                ui.strong(fmt2(&ex.tree_preview_label, root_cnt, child_cnt));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.blocks_count_badge, wiz.multi_specs.len()),
                        true,
                        wt,
                        pal,
                    );
                });
            });

            let mut nodes: Vec<RenderedTreeNode> = Vec::with_capacity(tree_order.len());
            let row_base_w = ui.available_width().max(380.0);
            for &(spec_idx, depth, parent_opt) in &tree_order {
                let sp = &wiz.multi_specs[spec_idx];
                let col_cnt = sp
                    .columns
                    .iter()
                    .filter(|c| c.include && sp.link_source_col_idx != Some(c.source_index))
                    .count();
                let badge = sp
                    .source
                    .table_name
                    .clone()
                    .unwrap_or_else(|| sp.source.display_name.clone());
                let is_root = matches!(sp.role, MultiSourceRole::Root);
                let indent = (depth.min(6) as f32) * 28.0;
                let mini_w = (row_base_w - indent - 26.0).max(240.0);
                let row_resp = ui.horizontal(|ui| {
                    if indent > 0.0 {
                        ui.add_space(indent);
                    }
                    let fr = egui::Frame::new()
                        .fill(if is_root {
                            wt.subtle_pill_bg
                        } else {
                            wt.surface_bg
                        })
                        .stroke(egui::Stroke::new(1.0_f32, wt.border))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin {
                            left: if is_root { 18 } else { 14 },
                            right: 14,
                            top: 10,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.set_width(mini_w);
                            ui.horizontal(|ui| {
                                draw_source_mono_badge(ui, &badge, wt, pal);
                                ui.label(
                                    egui::RichText::new(&sp.block_name)
                                        .strong()
                                        .color(wt.text_primary),
                                );
                                draw_count_pill(
                                    ui,
                                    &fmt1(&ex.cols_count_badge, col_cnt),
                                    is_root,
                                    wt,
                                    pal,
                                );
                                if !is_root {
                                    let val_sum = wiz
                                        .multi_link_summaries
                                        .get(spec_idx)
                                        .cloned()
                                        .unwrap_or_default();
                                    let has_cols = sp.link_source_col_idx.is_some()
                                        && sp.parent_key_col_idx.is_some();
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_link_status_pill(
                                                ui, &val_sum, has_cols, ex, wt, pal,
                                            );
                                        },
                                    );
                                }
                            });
                        });
                    if is_root {
                        paint_root_left_stripe(ui.painter(), fr.response.rect, wt.accent);
                    }
                    fr.response.rect
                });
                let rect = row_resp.inner;
                nodes.push(RenderedTreeNode {
                    spec_idx,
                    parent_spec_idx: parent_opt,
                    card_rect: rect,
                    header_y: rect.center().y,
                });
            }
            paint_tree_connectors(ui.painter(), &nodes, wt.tree_line);
        });

        // Card 2: Amostra de linhas por tabela (dados já em memória)
        if !wiz.multi_previews.is_empty() {
            draw_wizard_card(ui, wt, |ui| {
                let tab_labels: Vec<String> = tree_order
                    .iter()
                    .map(|&(si, depth, _)| {
                        let nm = &wiz.multi_specs[si].block_name;
                        if depth == 0 {
                            nm.clone()
                        } else {
                            format!("↳ {nm}")
                        }
                    })
                    .collect();
                let tab_refs: Vec<&str> = tab_labels.iter().map(String::as_str).collect();
                let mut active_pos = tree_order
                    .iter()
                    .position(|(si, _, _)| *si == wiz.active_multi_preview_tab)
                    .unwrap_or(0);
                egui::ScrollArea::horizontal()
                    .id_salt("xl_prev_tabs_hscroll")
                    .show(ui, |ui| {
                        wiz_segmented_tabs(
                            ui,
                            "xl_prev_seg_tabs",
                            &tab_refs,
                            &mut active_pos,
                            wt,
                            pal,
                        );
                    });
                if let Some(&(si, _, _)) = tree_order.get(active_pos) {
                    wiz.active_multi_preview_tab = si;
                    if let Some(prev) = wiz.multi_previews.get(si) {
                        draw_sample_preview_table(ui, prev, ex, wt, pal);
                    }
                }
            });
        }
    } else if let Some(prev) = &wiz.preview {
        draw_wizard_card(ui, wt, |ui| {
            draw_sample_preview_table(ui, prev, ex, wt, pal);
        });
    }

    if !wiz.is_multi() && wiz.mode == ExcelImportMode::AppendCurrent {
        let mapped_candidates: Vec<(usize, String, FieldId, ExcelColumnTypeChoice)> = wiz
            .append_mappings
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| match c.action {
                AppendColumnAction::MapToExisting(fid) if c.include => {
                    Some((idx, c.target_name.clone(), fid, c.choice))
                }
                _ => None,
            })
            .collect();
        if !mapped_candidates.is_empty() {
            draw_wizard_card(ui, wt, |ui| {
                draw_section_label(ui, &ex.dup_check_label, wt);
                let cur_dup_lbl = wiz
                    .dup_check_col_idx
                    .and_then(|i| mapped_candidates.iter().find(|(mi, _, _, _)| *mi == i))
                    .map(|(_, nm, _, _)| nm.as_str())
                    .unwrap_or(ex.dup_check_none.as_str());
                let mut chosen: Option<Option<(usize, FieldId, ExcelColumnTypeChoice)>> = None;
                wiz_dropdown(ui, "xl_dup_check_col", None, cur_dup_lbl, 280.0, wt, |ui| {
                    if ui
                        .selectable_label(wiz.dup_check_col_idx.is_none(), &ex.dup_check_none)
                        .clicked()
                    {
                        chosen = Some(None);
                        ui.memory_mut(|m| m.close_popup());
                    }
                    for (mi, nm, fid, ch) in &mapped_candidates {
                        if ui
                            .selectable_label(wiz.dup_check_col_idx == Some(*mi), nm)
                            .clicked()
                        {
                            chosen = Some(Some((*mi, *fid, *ch)));
                            ui.memory_mut(|m| m.close_popup());
                        }
                    }
                });
                if let Some(opt) = chosen {
                    match opt {
                        None => {
                            wiz.dup_check_col_idx = None;
                            wiz.dup_check_count = 0;
                        }
                        Some((mi, fid, ch)) => {
                            wiz.dup_check_col_idx = Some(mi);
                            wiz.dup_check_count =
                                count_append_key_duplicates(&AppendDuplicateCheck {
                                    doc: &app.document,
                                    path: &wiz.file_path,
                                    sheet_name: wiz.selected_sheet_name(),
                                    has_header: wiz.has_header,
                                    header_row_1based: wiz.parsed_header_row(),
                                    source_col_index: wiz.append_mappings[mi].source_index,
                                    target_type: wiz.target_type,
                                    target_field: fid,
                                    choice: ch,
                                });
                        }
                    }
                }
                if wiz.dup_check_count > 0 {
                    draw_info_banner(
                        ui,
                        &fmt2(&ex.dup_found_warn, wiz.dup_check_count, cur_dup_lbl),
                        true,
                        wt,
                        pal,
                    );
                    if wiz_small_action_button(ui, &ex.switch_to_merge, wt).clicked() {
                        switch_append_to_merge(wiz, &app.document);
                    }
                }
            });
        }
    } else if wiz.mode == ExcelImportMode::Merge {
        if wiz.merge_preview_loading {
            draw_wizard_card(ui, wt, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&ex.loading_sources);
                });
            });
        } else if let Some(Err(err_msg)) = &wiz.merge_preview_cache {
            draw_wizard_card(ui, wt, |ui| {
                draw_info_banner(ui, err_msg, true, wt, pal);
            });
        } else if let Some(Ok(m)) = wiz.merge_preview_cache.clone() {
            draw_wizard_card(ui, wt, |ui| {
                let summary_txt = fmt3(&ex.merge_summary_fmt, m.inserted, m.updated, m.deleted)
                    .replace("{3}", &m.error_count.to_string());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(summary_txt);
                    draw_count_pill(ui, &fmt1(&ex.merge_badge_new, m.inserted), true, wt, pal);
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.merge_badge_updated, m.updated),
                        false,
                        wt,
                        pal,
                    );
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.merge_badge_deleted, m.deleted),
                        false,
                        wt,
                        pal,
                    );
                    if m.error_count > 0 {
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.merge_badge_errors, m.error_count),
                            false,
                            wt,
                            pal,
                        );
                    }
                });
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.highlight_merge_changes,
                    &ex.highlight_changes_check,
                    wt,
                    pal,
                );
                if m.delete_half_count_warning {
                    draw_info_banner(ui, &ex.merge_delete_half_warn, true, wt, pal);
                }
                if wiz.merge_missing_policy == MergeMissingPolicy::Delete {
                    if !m.delete_safeguard_ok {
                        draw_info_banner(ui, &ex.merge_delete_blocked_warn, true, wt, pal);
                    } else {
                        let c_lbl = fmt2(&ex.merge_delete_confirm, m.deleted, m.deleted_children);
                        wiz_checkbox_pill(ui, &mut wiz.merge_delete_confirmed, &c_lbl, wt, pal);
                    }
                }
                if !m.validation_errors.is_empty() {
                    ui.horizontal(|ui| {
                        draw_info_banner(
                            ui,
                            &fmt1(&ex.validation_errors_count, m.validation_errors.len()),
                            true,
                            wt,
                            pal,
                        );
                        if wiz_small_action_button(ui, &ex.export_errors_csv, wt).clicked() {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_errors_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = validation_errors_to_csv_localized(
                                    &m.validation_errors,
                                    sep,
                                    app.locale,
                                );
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                    });
                    egui::ScrollArea::vertical()
                        .max_height(100.0)
                        .show(ui, |ui| {
                            for ve in m.validation_errors.iter().take(25) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "L{}: {} = '{}' ({})",
                                        ve.row_1based, ve.col_name, ve.raw_value, ve.reason
                                    ))
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                                );
                            }
                        });
                } else if !m.diffs.is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for d in m.diffs.iter().take(25) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "L{} [{}] {}: '{}' → '{}'",
                                        d.row_1based,
                                        d.block_name,
                                        d.col_name,
                                        d.old_value,
                                        d.new_value
                                    ))
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                                );
                            }
                        });
                }
            });
        }
    } else if has_dirty && !wiz.dirty_confirmed {
        draw_wizard_card(ui, wt, |ui| {
            draw_info_banner(ui, &ex.unsaved_confirm, true, wt, pal);
            wiz_checkbox_pill(ui, &mut wiz.dirty_confirmed, &ex.finish_import, wt, pal);
        });
    }
}

pub(super) fn draw_running_step_body(
    ui: &mut egui::Ui,
    wiz: &ExcelImportWizardState,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (done, total) = wiz.progress;
    let frac = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 22,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width((ui.available_width()).max(240.0));
                draw_progress_bar_styled(ui, frac, &fmt2(&ex.processing, done, total), wt, pal);
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);
}

pub(super) fn draw_done_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &mut EditorApp,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 22,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width((ui.available_width()).max(240.0));
                ui.spacing_mut().item_spacing.y = 10.0;
                if let Some((rows, cols)) = wiz.summary_new {
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(
                            egui::RichText::new(fmt2(&ex.imp_summary, rows, cols))
                                .color(wt.accent)
                                .strong(),
                        );
                    });
                }
                if let Some((rows, new_cols)) = wiz.summary_append {
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(
                            egui::RichText::new(fmt2(&ex.append_summary, rows, new_cols))
                                .color(wt.accent)
                                .strong(),
                        );
                    });
                }
                if let Some(m) = &wiz.summary_merge {
                    let summary_txt = fmt3(&ex.merge_summary_fmt, m.inserted, m.updated, m.deleted)
                        .replace("{3}", &m.error_count.to_string());
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(egui::RichText::new(summary_txt).color(wt.accent).strong());
                    });
                    ui.horizontal_wrapped(|ui| {
                        if !m.diffs.is_empty()
                            && wiz_small_action_button(ui, &ex.export_diffs_csv, wt).clicked()
                        {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_diffs_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = merge_diffs_to_csv_localized(&m.diffs, sep, app.locale);
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                        if !m.validation_errors.is_empty()
                            && wiz_small_action_button(ui, &ex.export_errors_csv, wt).clicked()
                        {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_errors_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = validation_errors_to_csv_localized(
                                    &m.validation_errors,
                                    sep,
                                    app.locale,
                                );
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                        if app.history.can_undo()
                            && wiz_small_action_button(ui, &ex.undo_import_btn, wt).clicked()
                        {
                            app.undo();
                        }
                    });
                } else if wiz.summary_append.is_some()
                    && app.history.can_undo()
                    && wiz_small_action_button(ui, &ex.undo_import_btn, wt).clicked()
                {
                    app.undo();
                }
                for w in &wiz.warnings {
                    draw_info_banner(ui, w, false, wt, pal);
                }
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);

    draw_wizard_card(ui, wt, |ui| {
        draw_section_label(ui, &ex.profile_section, wt);
        if wiz.profile_name_buf.is_empty() {
            wiz.profile_name_buf = app
                .document
                .schema
                .type_def(wiz.target_type)
                .map(|t| fmt1(&ex.profile_name_for_file, &t.name))
                .unwrap_or_else(|| ex.profile_name_default.clone());
        }
        ui.horizontal_wrapped(|ui| {
            wiz_inline_prefixed_text_edit(
                ui,
                "xl_done_profile_name",
                &ex.card_name_prefix,
                &mut wiz.profile_name_buf,
                220.0,
                wt,
                pal,
            );
            if wiz_small_action_button(ui, &ex.profile_save_btn, wt).clicked()
                && !wiz.profile_name_buf.trim().is_empty()
            {
                let cfg = snapshot_wizard_profile(wiz, &app.document);
                let tname = app
                    .document
                    .schema
                    .type_def(wiz.target_type)
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                app.save_import_profile(&wiz.profile_name_buf, &tname, &cfg);
            }
            if wiz_small_action_button(ui, &ex.profile_export_json, wt).clicked() {
                let cfg = snapshot_wizard_profile(wiz, &app.document);
                if let Ok(raw) = export_profile_json(&cfg) {
                    if let Some(jp) = app
                        .new_file_dialog()
                        .set_file_name(&ex.default_profile_json_name)
                        .add_filter("JSON", &["json"])
                        .save_file()
                    {
                        if let Err(err) = std::fs::write(jp, raw) {
                            let msg = app.format_store_error(&nestor_store::StoreError::Io(err));
                            wiz.error = Some(msg.clone());
                            app.error_banner = Some(msg);
                        }
                    }
                }
            }
        });
    });
}
