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

pub(super) fn draw_header(
    rctx: &mut GridRenderContext<'_>,
    header_rect: egui::Rect,
    header_line_h: f32,
    vis_sel: &VisibleSelection,
) -> Option<(FieldId, bool)> {
    let GridRenderContext {
        ui,
        app,
        pal,
        plan,
        body_rect,
        overlay_open,
        grid_layer_id,
    } = rctx;
    let body_rect = *body_rect;
    let overlay_open = *overlay_open;
    let grid_layer_id = *grid_layer_id;
    let pal = *pal;
    let plan = *plan;
    app.col_header_rects.clear();
    let header_total_h = header_rect.height();
    let group_band_h = (header_total_h - header_line_h * 2.0).max(0.0);
    let block_y = header_rect.top() + group_band_h;
    let col_y = block_y + header_line_h;
    let mut pending_toggle_collapse: Option<(FieldId, bool)> = None;
    let painter = ui.painter().clone();
    painter.rect_filled(header_rect, egui::CornerRadius::ZERO, pal.header_bg);
    painter.line_segment(
        [header_rect.left_bottom(), header_rect.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );
    let corner_rect =
        egui::Rect::from_min_size(header_rect.min, egui::vec2(ROW_MARGIN_W, header_total_h));
    painter.rect(
        corner_rect,
        egui::CornerRadius::ZERO,
        pal.margin_bg,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        corner_rect.center(),
        egui::Align2::CENTER_CENTER,
        "#",
        pal.fonts.small_font(),
        pal.text_muted,
    );
    if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            if corner_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                app.select_all_visible_in_block(app.document.schema.root_type);
            }
        }
    }

    let cols_header_rect = egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), header_rect.top()),
        header_rect.max,
    );
    let cols_header_clip = painter.with_clip_rect(cols_header_rect);
    let scrollbar_dragged = ui.ctx().is_being_dragged(egui::Id::new("h_scroll"))
        || ui.ctx().is_being_dragged(egui::Id::new("v_scroll"));
    if scrollbar_dragged {
        app.dragging_block = None;
        app.dragging_col = None;
    }

    // Faixa 0 (opcional): Colchetes e níveis de agrupamento de colunas (R64–R67)
    if group_band_h > 1.0 {
        let band_rect = egui::Rect::from_min_max(
            egui::pos2(body_rect.left(), header_rect.top()),
            egui::pos2(header_rect.right(), block_y),
        );
        let mut band_ctx = GridRenderContext {
            ui,
            app,
            pal,
            plan,
            body_rect,
            overlay_open,
            grid_layer_id,
        };
        draw_column_group_band(&mut band_ctx, band_rect);
    }

    // Linha 1: Blocos
    let blocks = app.layout.columns.blocks.clone();
    let mut pending_inline_block_edit_rect: Option<egui::Rect> = None;
    let mut pending_col_insert: Option<(TypeId, usize)> = None;
    let mut block_drop_target: Option<(TypeId, FieldId, FieldId, bool, f32)> = None;

    for block in &blocks {
        let bx = body_rect.left() + block.x - app.scroll_x;
        let h = if block.collapsed {
            header_line_h * 2.0
        } else {
            header_line_h
        };
        let b_rect = egui::Rect::from_min_size(egui::pos2(bx, block_y), egui::vec2(block.width, h));
        if b_rect.right() < body_rect.left() || b_rect.left() > header_rect.right() {
            continue;
        }
        let is_block_focused =
            app.focused_header == Some(FocusedHeaderTarget::Block(block.type_id));
        let (bg, fg) = if block.collapsed {
            (pal.collapsed_bg, pal.text_muted)
        } else {
            pal.block_header_colors(block.depth)
        };
        cols_header_clip.rect(
            b_rect,
            egui::CornerRadius::ZERO,
            bg,
            egui::Stroke::new(
                if is_block_focused { 1.8_f32 } else { 1.0_f32 },
                if is_block_focused {
                    pal.accent
                } else {
                    pal.block_sep
                },
            ),
            egui::StrokeKind::Inside,
        );

        let arrow_icon = if block.collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        let title_clip = cols_header_clip.with_clip_rect(b_rect.shrink2(egui::vec2(4.0, 2.0)));
        let mut grip_rect_opt = None;
        let chev_rect = if block.collapsed {
            egui::Rect::from_center_size(b_rect.center(), egui::vec2(20.0, 20.0))
        } else {
            let has_grip = block.parent_type.is_some() && block.width > 110.0;
            if has_grip {
                let g_rect = egui::Rect::from_min_size(
                    egui::pos2(b_rect.left() + 2.0, b_rect.top()),
                    egui::vec2(14.0, header_line_h),
                );
                grip_rect_opt = Some(g_rect);
                draw_icon(
                    &title_clip,
                    egui::Rect::from_center_size(g_rect.center(), egui::vec2(10.0, 14.0)),
                    Icon::GripDots,
                    fg,
                );
            }
            let cx_off = if has_grip { 22.0 } else { 12.0 };
            egui::Rect::from_min_size(
                egui::pos2(b_rect.left() + cx_off - 8.0, b_rect.top()),
                egui::vec2(20.0, header_line_h),
            )
        };

        let block_resize_rect = if block.collapsed {
            Some(egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 4.0, b_rect.top()),
                egui::vec2(8.0, h),
            ))
        } else {
            Some(egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 4.0, b_rect.top()),
                egui::vec2(8.0, header_line_h),
            ))
        };

        if block.collapsed {
            let chev_hovered = !overlay_open
                && app.dragging_block.is_none()
                && app.resizing_collapsed_width.is_none()
                && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
                    b_rect.contains(p)
                        && !block_resize_rect.is_some_and(|r| r.contains(p))
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, p)
                });
            draw_icon(
                &title_clip,
                egui::Rect::from_center_size(chev_rect.center(), egui::vec2(11.0, 11.0)),
                arrow_icon,
                if chev_hovered { pal.text_accent } else { fg },
            );
        } else {
            draw_icon(
                &title_clip,
                egui::Rect::from_center_size(chev_rect.center(), egui::vec2(11.0, 11.0)),
                arrow_icon,
                fg,
            );
            let editing_block_here = matches!(
                &app.header_rename,
                Some(hr) if matches!(hr.kind, InlineHeaderKind::Block { type_id, .. } if type_id == block.type_id)
            );
            let title_x = chev_rect.right() + 2.0;
            if editing_block_here {
                pending_inline_block_edit_rect = Some(egui::Rect::from_min_max(
                    egui::pos2(title_x, b_rect.top() + 2.0),
                    egui::pos2(
                        (b_rect.right() - 46.0).max(title_x + 80.0),
                        b_rect.bottom() - 2.0,
                    ),
                ));
            } else {
                let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
                    egui::pos2(title_x, b_rect.top()),
                    egui::pos2((b_rect.right() - 44.0).max(title_x + 20.0), b_rect.bottom()),
                ));
                text_clip.text(
                    egui::pos2(title_x, b_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &block.title,
                    pal.fonts.body_font(),
                    fg,
                );
            }
        }

        // Canto superior da barra do registro na linha 2 do cabeçalho (seleciona tudo no bloco)
        if block.has_record_bar {
            let corner_bar_rect = egui::Rect::from_min_size(
                egui::pos2(bx, col_y),
                egui::vec2(RECORD_BAR_WIDTH, header_line_h),
            );
            if corner_bar_rect.right() >= body_rect.left()
                && corner_bar_rect.left() <= header_rect.right()
            {
                cols_header_clip.rect(
                    corner_bar_rect,
                    egui::CornerRadius::ZERO,
                    pal.record_bar_corner_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                let tri = vec![
                    egui::pos2(
                        corner_bar_rect.right() - 2.0,
                        corner_bar_rect.bottom() - 10.0,
                    ),
                    egui::pos2(
                        corner_bar_rect.right() - 2.0,
                        corner_bar_rect.bottom() - 2.0,
                    ),
                    egui::pos2(
                        corner_bar_rect.right() - 10.0,
                        corner_bar_rect.bottom() - 2.0,
                    ),
                ];
                cols_header_clip.add(egui::Shape::convex_polygon(
                    tri,
                    pal.record_bar_corner_tri,
                    egui::Stroke::NONE,
                ));
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if corner_bar_rect.contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            app.select_all_visible_in_block(block.type_id);
                        }
                    }
                }
            }
        }

        let mut plus_rect_opt = None;
        let mut menu_rect_opt = None;
        if !block.collapsed && block.width > 92.0 {
            let plus_rect = egui::Rect::from_min_size(
                egui::pos2(
                    b_rect.right() - 42.0,
                    b_rect.top() + (header_line_h - 18.0) * 0.5,
                ),
                egui::vec2(17.0, 18.0),
            );
            let menu_rect = egui::Rect::from_min_size(
                egui::pos2(
                    b_rect.right() - 22.0,
                    b_rect.top() + (header_line_h - 18.0) * 0.5,
                ),
                egui::vec2(17.0, 18.0),
            );
            plus_rect_opt = Some(plus_rect);
            menu_rect_opt = Some(menu_rect);
            cols_header_clip.rect(
                plus_rect,
                egui::CornerRadius::same(3),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            draw_icon(
                &cols_header_clip,
                egui::Rect::from_center_size(plus_rect.center(), egui::vec2(11.0, 11.0)),
                Icon::Plus,
                fg,
            );
            cols_header_clip.rect(
                menu_rect,
                egui::CornerRadius::same(3),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            draw_icon(
                &cols_header_clip,
                egui::Rect::from_center_size(menu_rect.center(), egui::vec2(12.0, 12.0)),
                Icon::MoreDots,
                fg,
            );
        }

        // Tooltips dedicados no chevron e alça de arraste (R52 / R57)
        if !overlay_open && app.dragging_block.is_none() {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, hpos) {
                    if let Some(br_rect) = block_resize_rect.filter(|r| r.contains(hpos)) {
                        let _ = br_rect;
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    } else if block.collapsed && b_rect.contains(hpos) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        let breadcrumb = app.document.schema.block_path(block.type_id).join(" › ");
                        ui.interact(
                            b_rect,
                            ui.id().with(("blk_collapsed_hdr_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(fmt1(&app.t().grid.collapsed_label_tip, breadcrumb));
                    } else if chev_rect.contains(hpos) {
                        ui.interact(
                            chev_rect,
                            ui.id().with(("blk_chev_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(&app.t().grid.collapse_block_tip);
                    } else if grip_rect_opt.is_some_and(|r| r.contains(hpos)) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                        ui.interact(
                            grip_rect_opt.unwrap(),
                            ui.id().with(("blk_grip_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(&app.t().grid.drag_block_tip);
                    }
                }
            }
        }

        // Arrastar bloco irmão ou redimensionar bloco / largura recolhida (R57–R61)
        if !overlay_open && !scrollbar_dragged && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if cols_header_rect.contains(pos)
                    && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                {
                    if let Some(br_rect) = block_resize_rect.filter(|r| r.contains(pos)) {
                        let _ = br_rect;
                        if block.collapsed {
                            app.resizing_collapsed_width =
                                Some((pos.x, app.collapsed_block_width, b_rect.right()));
                        } else {
                            let init_widths: Vec<(FieldId, f32)> = app
                                .layout
                                .columns
                                .leaves
                                .iter()
                                .filter_map(|c| match c.kind {
                                    LeafKind::Scalar { field_id, .. }
                                        if c.owner_type == block.type_id =>
                                    {
                                        Some((field_id, c.width))
                                    }
                                    _ => None,
                                })
                                .collect();
                            let sum_w: f32 = init_widths.iter().map(|(_, w)| *w).sum();
                            if !init_widths.is_empty() && sum_w > 0.0 {
                                app.resizing_block = Some(BlockResizeState {
                                    type_id: block.type_id,
                                    start_mouse_x: pos.x,
                                    initial_widths: init_widths,
                                    initial_total_w: sum_w,
                                    guide_x: b_rect.right(),
                                });
                            }
                        }
                    } else if !block.collapsed
                        && b_rect.contains(pos)
                        && !chev_rect.contains(pos)
                        && !plus_rect_opt.is_some_and(|r| r.contains(pos))
                        && !menu_rect_opt.is_some_and(|r| r.contains(pos))
                    {
                        if let (Some(parent_type), Some(coll_fid)) =
                            (block.parent_type, block.collection_field)
                        {
                            app.dragging_block = Some(BlockDragState {
                                parent_type,
                                collection_field: coll_fid,
                                title: block.title.clone(),
                                start_x: pos.x,
                                current_x: pos.x,
                                active: grip_rect_opt.is_some_and(|r| r.contains(pos)),
                            });
                        }
                    }
                }
            }
        }

        // Alvo durante arrasto de bloco irmão
        if let Some(drag) = &app.dragging_block {
            if drag.active {
                if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                    if drag.parent_type == block.parent_type.unwrap_or(block.type_id)
                        && block.parent_type.is_some()
                        && block.collection_field.is_some()
                    {
                        let subtree_right = body_rect.left() + block.subtree_end_x - app.scroll_x;
                        let span_rect = egui::Rect::from_min_max(
                            egui::pos2(b_rect.left(), block_y),
                            egui::pos2(subtree_right, block_y + header_line_h),
                        );
                        if span_rect.contains(egui::pos2(hpos.x, b_rect.center().y)) {
                            let after = hpos.x >= b_rect.center().x;
                            let drop_x = if after { subtree_right } else { b_rect.left() };
                            if let Some(target_cfid) = block.collection_field {
                                block_drop_target = Some((
                                    drag.parent_type,
                                    drag.collection_field,
                                    target_cfid,
                                    after,
                                    drop_x,
                                ));
                            }
                        }
                    }
                }
            }
        }

        // Cliques no cabeçalho do bloco (R46/R47/R52/R53)
        if !overlay_open
            && app.resizing_block.is_none()
            && app.resizing_collapsed_width.is_none()
            && !app.dragging_block.as_ref().is_some_and(|d| d.active)
        {
            if ui.input(|i| {
                i.pointer
                    .button_double_clicked(egui::PointerButton::Primary)
            }) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if b_rect.contains(pos)
                        && !chev_rect.contains(pos)
                        && !plus_rect_opt.is_some_and(|r| r.contains(pos))
                        && !menu_rect_opt.is_some_and(|r| r.contains(pos))
                        && !block_resize_rect.is_some_and(|r| r.contains(pos))
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                    {
                        app.start_rename_block_inline(block.type_id);
                    }
                }
            } else if ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        && !block_resize_rect.is_some_and(|r| r.contains(pos))
                    {
                        if block.collapsed && b_rect.contains(pos) {
                            if let Some(cfid) = block.collection_field {
                                pending_toggle_collapse = Some((cfid, false));
                            }
                        } else if chev_rect.contains(pos) {
                            if let Some(cfid) = block.collection_field {
                                pending_toggle_collapse = Some((cfid, !block.collapsed));
                            }
                        } else if plus_rect_opt.is_some_and(|r| r.contains(pos)) {
                            // R46: `+` do cabeçalho do bloco adiciona registro raiz ou filho
                            if block.type_id == app.document.schema.root_type {
                                app.insert_root_record();
                            } else if let (Some(parent_tid), Some(cfid)) =
                                (block.parent_type, block.collection_field)
                            {
                                let parent_rec = app
                                    .find_ancestor_record_of_type(parent_tid)
                                    .or_else(|| app.view_cache.visible_roots.first().copied());
                                if let Some(pid) = parent_rec {
                                    app.insert_child_record(pid, cfid, block.type_id);
                                }
                            }
                        } else if let Some(menu_rect) = menu_rect_opt.filter(|r| r.contains(pos)) {
                            app.context_menu = Some(ContextMenuState::open(
                                ContextTarget::HeaderBlock {
                                    type_id: block.type_id,
                                    collection_field: block.collection_field,
                                },
                                egui::pos2(menu_rect.left(), menu_rect.bottom()),
                            ));
                        } else if b_rect.contains(pos) {
                            // R52: clique no título apenas foca/seleciona o bloco, NÃO recolhe
                            app.focused_header = Some(FocusedHeaderTarget::Block(block.type_id));
                        }
                    }
                }
            }
        }
        if !overlay_open && ui.input(|i| i.pointer.secondary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if b_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    app.context_menu = Some(ContextMenuState::open(
                        ContextTarget::HeaderBlock {
                            type_id: block.type_id,
                            collection_field: block.collection_field,
                        },
                        pos,
                    ));
                }
            }
        }

        // Botão `+` ao fim da linha de rótulos de coluna do bloco (R44)
        if !block.collapsed {
            let end_col_plus = egui::Rect::from_center_size(
                egui::pos2(b_rect.right() - 10.0, col_y + header_line_h * 0.5),
                egui::vec2(14.0, 14.0),
            );
            let show_end_plus = b_rect.width() > 64.0;
            if show_end_plus && end_col_plus.right() <= header_rect.right() + 4.0 {
                let hovered = !overlay_open
                    && ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|p| end_col_plus.expand(3.0).contains(p));
                cols_header_clip.rect(
                    end_col_plus,
                    egui::CornerRadius::same(7),
                    if hovered { pal.accent } else { pal.band_even },
                    egui::Stroke::new(1.0_f32, pal.accent),
                    egui::StrokeKind::Inside,
                );
                draw_icon(
                    &cols_header_clip,
                    end_col_plus.shrink(3.0),
                    Icon::Plus,
                    if hovered {
                        egui::Color32::WHITE
                    } else {
                        pal.text_accent
                    },
                );
                if hovered {
                    ui.interact(
                        end_col_plus,
                        ui.id().with(("add_col_end_tip", block.type_id)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(&app.t().grid.insert_col_here_tip);
                }
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if end_col_plus.expand(3.0).contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            let end_idx = app
                                .document
                                .schema
                                .type_def(block.type_id)
                                .map(|td| td.fields.len())
                                .unwrap_or(0);
                            pending_col_insert = Some((block.type_id, end_idx));
                        }
                    }
                }
            }
        }
    }

    // Marcador fantasma `+ Nova coleção` ao fim dos blocos (R46)
    {
        let ghost_x = body_rect.left() + app.layout.columns.total_width - app.scroll_x + 6.0;
        if ghost_x < header_rect.right() - 24.0 && ghost_x + 128.0 > body_rect.left() {
            let ghost_rect = egui::Rect::from_min_size(
                egui::pos2(ghost_x, block_y + 2.0),
                egui::vec2(124.0, header_line_h - 4.0),
            );
            let hovered = !overlay_open
                && ui
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| ghost_rect.contains(p));
            cols_header_clip.rect(
                ghost_rect,
                egui::CornerRadius::same(4),
                if hovered {
                    pal.accent_soft
                } else {
                    pal.band_even
                },
                egui::Stroke::new(
                    1.0_f32,
                    if hovered {
                        pal.accent
                    } else {
                        pal.ribbon_border
                    },
                ),
                egui::StrokeKind::Inside,
            );
            cols_header_clip.text(
                ghost_rect.center(),
                egui::Align2::CENTER_CENTER,
                &app.t().grid.new_collection_ghost,
                pal.fonts.small_font(),
                if hovered {
                    pal.text_accent
                } else {
                    pal.text_muted
                },
            );
            if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if ghost_rect.contains(pos)
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                    {
                        let target_parent = match app.focused_header {
                            Some(FocusedHeaderTarget::Block(tid)) => tid,
                            _ => app.document.schema.root_type,
                        };
                        app.start_insert_collection_inline(target_parent);
                    }
                }
            }
        }
    }

    // Feedback visual ativo do arraste de bloco irmão (R58)
    if let Some(mut drag) = app.dragging_block.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                drag.current_x = hpos.x;
                if (hpos.x - drag.start_x).abs() >= 8.0 {
                    drag.active = true;
                }
                if drag.active {
                    // Auto-scroll horizontal próximo às bordas da janela
                    if hpos.x < body_rect.left() + 34.0 {
                        app.scroll_x = (app.scroll_x - 10.0).max(0.0);
                    } else if hpos.x > header_rect.right() - 34.0 {
                        let max_sx = (app.layout.total_width() - body_rect.width()).max(0.0);
                        app.scroll_x = (app.scroll_x + 10.0).min(max_sx);
                    }

                    // Miniatura translúcida seguindo o cursor
                    let ghost_r = egui::Rect::from_center_size(
                        egui::pos2(hpos.x, block_y + header_line_h * 0.5),
                        egui::vec2(120.0, header_line_h - 4.0),
                    );
                    painter.rect(
                        ghost_r,
                        egui::CornerRadius::same(4),
                        egui::Color32::from_rgba_unmultiplied(
                            pal.accent.r(),
                            pal.accent.g(),
                            pal.accent.b(),
                            180,
                        ),
                        egui::Stroke::new(1.5_f32, pal.title_bar_bg),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        ghost_r.center(),
                        egui::Align2::CENTER_CENTER,
                        &drag.title,
                        pal.fonts.small_font(),
                        egui::Color32::WHITE,
                    );

                    if let Some((_, _, _, _, drop_x)) = block_drop_target {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        painter.line_segment(
                            [
                                egui::pos2(drop_x, block_y),
                                egui::pos2(drop_x, body_rect.bottom()),
                            ],
                            egui::Stroke::new(2.5_f32, pal.accent),
                        );
                    } else {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        egui::Area::new(egui::Id::new("block_drag_invalid_hint"))
                            .order(egui::Order::Tooltip)
                            .fixed_pos(egui::pos2(hpos.x + 12.0, hpos.y + 16.0))
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(&app.t().grid.drag_block_invalid_tip)
                                            .size(pal.fonts.small),
                                    );
                                });
                            });
                    }
                }
            }
            app.dragging_block = Some(drag);
        } else if drag.active {
            if let Some((parent_tid, moved_fid, target_fid, after, _)) = block_drop_target {
                app.reorder_block_sibling_to(parent_tid, moved_fid, target_fid, after);
            }
        }
    }

    // Linha 2: Colunas folha visíveis
    let leaves = visible_leaves_slice(app, plan).to_vec();
    let mut pending_inline_col_edit_rect: Option<egui::Rect> = None;

    for col in &leaves {
        let cx = body_rect.left() + col.x - app.scroll_x;
        let c_rect =
            egui::Rect::from_min_size(egui::pos2(cx, col_y), egui::vec2(col.width, header_line_h));

        match &col.kind {
            LeafKind::CollapsedBlock { .. } => {}
            LeafKind::CollapsedGroupMarker {
                group_id,
                hidden_fields,
                has_active_filter,
                ..
            } => {
                // R65 / R69: marcador visível entre colunas vizinhas para grupo recolhido
                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    pal.collapsed_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                let mx = c_rect.center().x;
                cols_header_clip.line_segment(
                    [
                        egui::pos2(mx - 2.0, c_rect.top() + 3.0),
                        egui::pos2(mx - 2.0, c_rect.bottom() - 3.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                cols_header_clip.line_segment(
                    [
                        egui::pos2(mx + 2.0, c_rect.top() + 3.0),
                        egui::pos2(mx + 2.0, c_rect.bottom() - 3.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                if *has_active_filter {
                    cols_header_clip.circle_filled(
                        egui::pos2(c_rect.center().x, c_rect.top() + 5.0),
                        3.0,
                        pal.accent,
                    );
                }
                if !overlay_open {
                    let resp = ui
                        .interact(
                            c_rect,
                            ui.id().with(("collapsed_grp_hdr", *group_id)),
                            egui::Sense::click(),
                        )
                        .on_hover_text(fmt1(
                            &app.t().grid.group_hidden_marker_tip,
                            hidden_fields.len(),
                        ));
                    if resp.clicked() {
                        app.view.toggle_column_group(*group_id);
                        app.view_dirty = true;
                        app.rebuild_view_and_layout();
                    }
                }
            }
            LeafKind::EmptyTypePlaceholder { type_id } => {
                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    pal.header_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                cols_header_clip.text(
                    egui::pos2(c_rect.left() + 8.0, c_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &app.t().grid.add_column_placeholder,
                    pal.fonts.small_font(),
                    pal.text_muted,
                );
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if c_rect.contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            pending_col_insert = Some((*type_id, 0));
                        }
                    }
                }
            }
            LeafKind::SiblingChart {
                chart_id,
                type_id,
                title,
            } => {
                let hit_grid = ui
                    .input(|i| i.pointer.interact_pos())
                    .is_some_and(|p| pointer_hits_grid_layer(ui.ctx(), grid_layer_id, p));
                crate::charts::draw_chart_column_header(
                    ui,
                    &cols_header_clip,
                    app,
                    pal,
                    c_rect,
                    *chart_id,
                    *type_id,
                    title,
                    overlay_open,
                    hit_grid,
                );
            }
            LeafKind::Scalar {
                field_id,
                field_name,
                ..
            } => {
                app.col_header_rects.insert(*field_id, c_rect);
                let has_filter = app.view.filters.get(field_id).is_some_and(|f| !f.is_noop());
                let sort_dir = app
                    .view
                    .sorts
                    .get(&col.owner_type)
                    .filter(|s| s.field_id == *field_id)
                    .map(|s| s.direction);
                let has_agg = app
                    .view
                    .aggregations
                    .get(field_id)
                    .is_some_and(|a| !a.is_empty());

                let is_col_selected = matches!(
                    &app.view.selection,
                    Some(Selection::Columns(cols))
                        if cols.contains(&(col.owner_type, *field_id))
                );
                let has_cell_selected_in_col = vis_sel
                    .selected_cells
                    .iter()
                    .any(|a| a.field_id == *field_id)
                    || vis_sel.range_boxes.iter().any(|&(min_x, max_x, ..)| {
                        (col.x + col.width) > min_x + 0.5 && col.x < max_x - 0.5
                    });
                let is_col_focused = app.focused_header
                    == Some(FocusedHeaderTarget::Column(col.owner_type, *field_id));
                let col_formula_canon = app
                    .document
                    .schema
                    .find_field(*field_id)
                    .and_then(|(_, f)| f.formula.clone());
                let active_ref_color = app
                    .formula_edit
                    .as_ref()
                    .and_then(|s| s.active_refs.iter().find(|r| r.field_id == Some(*field_id)))
                    .map(|r| pal.formula_ref_colors[r.color_index % pal.formula_ref_colors.len()]);

                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    if let Some(rc) = active_ref_color {
                        rc.linear_multiply(0.16)
                    } else if is_col_selected || has_cell_selected_in_col {
                        pal.record_bar_selected_bg
                    } else if has_filter || sort_dir.is_some() {
                        pal.accent_soft
                    } else {
                        pal.header_bg
                    },
                    egui::Stroke::new(
                        if active_ref_color.is_some() || is_col_focused {
                            1.8_f32
                        } else {
                            1.0_f32
                        },
                        if let Some(rc) = active_ref_color {
                            rc
                        } else if is_col_focused {
                            pal.accent
                        } else {
                            pal.grid_line
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                if is_col_selected || has_cell_selected_in_col {
                    cols_header_clip.line_segment(
                        [
                            egui::pos2(c_rect.left(), c_rect.bottom() - 1.0),
                            egui::pos2(c_rect.right(), c_rect.bottom() - 1.0),
                        ],
                        egui::Stroke::new(2.0_f32, pal.accent),
                    );
                }

                // Rename / criação inline no cabeçalho (R44 / R45)
                let editing_this_col = matches!(
                    &app.header_rename,
                    Some(hr) if matches!(hr.kind, InlineHeaderKind::Column { field_id: fid, .. } if fid == *field_id)
                );
                if editing_this_col {
                    pending_inline_col_edit_rect = Some(c_rect);
                } else {
                    let mut text_left = c_rect.left() + 6.0;
                    if col_formula_canon.is_some() {
                        let fx_ic_rect = egui::Rect::from_center_size(
                            egui::pos2(c_rect.left() + 12.0, c_rect.center().y),
                            egui::vec2(12.0, 12.0),
                        );
                        draw_icon(&cols_header_clip, fx_ic_rect, Icon::Fx, pal.accent);
                        text_left += 15.0;
                    }
                    let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
                        c_rect.min,
                        egui::pos2(c_rect.right() - 34.0, c_rect.bottom()),
                    ));
                    text_clip.text(
                        egui::pos2(text_left, c_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        field_name,
                        pal.fonts.body_font(),
                        if has_filter || sort_dir.is_some() {
                            pal.text_accent
                        } else {
                            pal.text_primary
                        },
                    );
                    if let Some(canon) = &col_formula_canon {
                        if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                            if c_rect.contains(hpos) {
                                let disp = canonical_to_display(
                                    canon,
                                    col.owner_type,
                                    &app.document.schema,
                                    app.formula_locale(),
                                );
                                ui.interact(
                                    c_rect,
                                    ui.id().with(("hdr_fx_tip", *field_id)),
                                    egui::Sense::hover(),
                                )
                                .on_hover_text(fmt1(
                                    &app.t().formulas.header_formula_tooltip,
                                    disp,
                                ));
                            }
                        }
                    }
                }

                // Botão Σ e botão ▾ estilo Excel (ícones vetoriais)
                let btn_top = c_rect.top() + (header_line_h - 16.0) * 0.5;
                let sig_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 35.0, btn_top),
                    egui::vec2(14.0, 16.0),
                );
                let flt_w = if sort_dir.is_some() || has_filter {
                    20.0
                } else {
                    16.0
                };
                let flt_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - flt_w - 3.0, btn_top),
                    egui::vec2(flt_w, 16.0),
                );
                let resize_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 4.0, c_rect.top() + 8.0),
                    egui::vec2(8.0, (header_line_h - 8.0).max(8.0)),
                );
                let border_plus_zone = egui::Rect::from_center_size(
                    egui::pos2(c_rect.right(), c_rect.top() + 5.0),
                    egui::vec2(12.0, 12.0),
                );

                draw_icon(
                    &cols_header_clip,
                    egui::Rect::from_center_size(sig_rect.center(), egui::vec2(10.0, 10.0)),
                    Icon::Sigma,
                    if has_agg { pal.accent } else { pal.text_muted },
                );

                let flt_bg = if has_filter || sort_dir.is_some() {
                    pal.accent
                } else {
                    pal.band_even
                };
                let flt_fg = if has_filter || sort_dir.is_some() {
                    egui::Color32::WHITE
                } else {
                    pal.text_primary
                };
                cols_header_clip.rect(
                    flt_rect,
                    egui::CornerRadius::same(2),
                    flt_bg,
                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                    egui::StrokeKind::Inside,
                );
                match sort_dir {
                    Some(SortDirection::Asc) => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::SortAsc,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    Some(SortDirection::Desc) => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::SortDesc,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    None if has_filter => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::Filter,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    None => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(flt_rect.center(), egui::vec2(9.0, 9.0)),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                }

                // R44: botão `+` ao passar o mouse na borda entre colunas
                let hover_border_plus = !overlay_open
                    && app.resizing_col.is_none()
                    && ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|pos| border_plus_zone.contains(pos));
                if hover_border_plus {
                    let pill = egui::Rect::from_center_size(
                        border_plus_zone.center(),
                        egui::vec2(13.0, 13.0),
                    );
                    painter.circle_filled(pill.center(), 6.5, pal.accent);
                    draw_icon(&painter, pill.shrink(2.5), Icon::Plus, egui::Color32::WHITE);
                    ui.interact(
                        pill,
                        ui.id().with(("col_mid_plus", *field_id)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(&app.t().grid.insert_col_here_tip);
                }

                // Interações no cabeçalho da coluna
                if !overlay_open {
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        if resize_rect.contains(pos) && !hover_border_plus {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                    }
                    if ui.input(|i| i.pointer.primary_clicked()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if app.formula_edit.is_some() && c_rect.contains(pos) {
                                    app.insert_formula_header_reference(col.owner_type, *field_id);
                                } else if hover_border_plus {
                                    let idx = app
                                        .document
                                        .schema
                                        .type_def(col.owner_type)
                                        .and_then(|td| {
                                            td.fields.iter().position(|f| f.id == *field_id)
                                        })
                                        .map(|p| p + 1)
                                        .unwrap_or(0);
                                    pending_col_insert = Some((col.owner_type, idx));
                                } else if flt_rect.contains(pos) {
                                    app.open_filter_popover(
                                        *field_id,
                                        egui::pos2(
                                            flt_rect.left().min(header_rect.right() - 456.0),
                                            c_rect.bottom() + 2.0,
                                        ),
                                    );
                                } else if sig_rect.contains(pos) {
                                    app.agg_popover = Some(crate::state::AggPopoverState {
                                        field_id: *field_id,
                                        anchor_pos: egui::pos2(
                                            sig_rect.left(),
                                            c_rect.bottom() + 2.0,
                                        ),
                                        just_opened: true,
                                    });
                                }
                            }
                        }
                    }
                    if ui.input(|i| {
                        i.pointer
                            .button_double_clicked(egui::PointerButton::Primary)
                    }) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if resize_rect.contains(pos) {
                                    auto_fit_column(ui, app, pal, col.owner_type, *field_id);
                                } else if c_rect.contains(pos) {
                                    app.start_rename_column_inline(col.owner_type, *field_id);
                                }
                            }
                        }
                    }
                    if ui.input(|i| i.pointer.secondary_clicked()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if c_rect.contains(pos)
                                && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                            {
                                app.context_menu = Some(ContextMenuState::open(
                                    ContextTarget::HeaderColumn {
                                        type_id: col.owner_type,
                                        field_id: *field_id,
                                    },
                                    pos,
                                ));
                            }
                        }
                    }

                    // Redimensionamento, seleção de coluna e drag-and-drop para reordenar
                    if !scrollbar_dragged
                        && ui.input(|i| i.pointer.primary_pressed())
                        && app.formula_edit.is_none()
                    {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if cols_header_rect.contains(pos)
                                && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                                && !border_plus_zone.contains(pos)
                            {
                                if let Some(fid) = ui.ctx().memory(|m| m.focused()) {
                                    ui.ctx().memory_mut(|m| m.surrender_focus(fid));
                                }
                                if resize_rect.contains(pos) {
                                    app.resizing_col = Some((*field_id, pos.x, col.width));
                                } else if c_rect.contains(pos)
                                    && !flt_rect.contains(pos)
                                    && !sig_rect.contains(pos)
                                {
                                    app.dragging_col = Some((col.owner_type, *field_id, pos.x));
                                }
                            }
                        }
                    }
                    if let Some((drag_tid, drag_fid, start_x)) = app.dragging_col {
                        if ui.input(|i| i.pointer.primary_down()) {
                            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                                if (hpos.x - start_x).abs() >= 6.0
                                    && drag_tid == col.owner_type
                                    && drag_fid != *field_id
                                    && c_rect.contains(hpos)
                                {
                                    let drop_x = if hpos.x < c_rect.center().x {
                                        c_rect.left()
                                    } else {
                                        c_rect.right()
                                    };
                                    cols_header_clip.line_segment(
                                        [
                                            egui::pos2(drop_x, c_rect.top()),
                                            egui::pos2(drop_x, c_rect.bottom()),
                                        ],
                                        egui::Stroke::new(2.0_f32, pal.accent),
                                    );
                                }
                            }
                        }
                        if ui.input(|i| i.pointer.primary_released()) {
                            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                                if c_rect.contains(pos) && drag_tid == col.owner_type {
                                    if (pos.x - start_x).abs() >= 6.0 && drag_fid != *field_id {
                                        reorder_column(app, drag_tid, drag_fid, *field_id);
                                    } else if (pos.x - start_x).abs() < 6.0
                                        && drag_fid == *field_id
                                        && !flt_rect.contains(pos)
                                        && !sig_rect.contains(pos)
                                        && !resize_rect.contains(pos)
                                    {
                                        let shift = ui.input(|i| i.modifiers.shift);
                                        let ctrl =
                                            ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                                        app.focused_header = Some(FocusedHeaderTarget::Column(
                                            col.owner_type,
                                            *field_id,
                                        ));
                                        app.select_column(col.owner_type, *field_id, shift, ctrl);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some((tid, idx)) = pending_col_insert {
        app.start_insert_column_inline(tid, idx);
    }

    if let Some(edit_rect) = pending_inline_col_edit_rect.or(pending_inline_block_edit_rect) {
        draw_inline_header_editor(ui.ctx(), app, pal, edit_rect);
    }

    // Atualizar resize ativo de coluna ou bloco
    if let Some((rfid, start_x, start_w)) = app.resizing_col {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_w = (start_w + (pos.x - start_x)).clamp(52.0, 600.0);
                app.set_column_width(rfid, new_w);
            }
        } else {
            app.resizing_col = None;
        }
    }
    if let Some(mut br) = app.resizing_block.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let target_total = (br.initial_total_w + (pos.x - br.start_mouse_x))
                    .max((br.initial_widths.len() as f32) * 52.0);
                let scale = target_total / br.initial_total_w.max(1.0);
                for &(fid, init_w) in &br.initial_widths {
                    app.set_column_width(fid, (init_w * scale).clamp(52.0, 600.0));
                }
                if let Some(&bidx) = app.layout.columns.block_by_type.get(&br.type_id) {
                    let blk = &app.layout.columns.blocks[bidx];
                    br.guide_x = body_rect.left() + blk.x + blk.width - app.scroll_x;
                }
            }
            app.resizing_block = Some(br);
        }
    }
    if let Some((start_x, start_w, _)) = app.resizing_collapsed_width.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            let mut next_guide_x = start_x;
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_w = (start_w + (pos.x - start_x))
                    .clamp(COLLAPSED_BLOCK_MIN_WIDTH, COLLAPSED_BLOCK_MAX_WIDTH);
                app.set_collapsed_block_width(new_w, false);
                next_guide_x = pos.x;
            }
            app.resizing_collapsed_width = Some((start_x, start_w, next_guide_x));
        } else {
            app.save_prefs();
        }
    }
    if ui.input(|i| i.pointer.primary_released()) {
        app.dragging_col = None;
    }
    pending_toggle_collapse
}

pub(super) fn auto_fit_column(
    ui: &egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    type_id: TypeId,
    field_id: FieldId,
) {
    let Some((_, fdef)) = app.document.schema.find_field(field_id) else {
        return;
    };
    let sk = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
    let header_w = ui.fonts(|f| {
        f.layout_no_wrap(fdef.name.clone(), pal.fonts.body_font(), pal.text_primary)
            .size()
            .x
    }) + 46.0;
    let mut max_w = header_w;
    for rec in app.document.iter_records().take(500) {
        if rec.type_id == type_id {
            let addr = CellAddress::new(rec.id, field_id);
            let resolved = resolve_format(None, Some(&fdef.format), sk);
            let val = app.view_cache.eval_cell_as_value(&app.document, addr);
            let txt = format_value_with_locale(&val, &resolved, app.number_locale());
            if !txt.is_empty() {
                let font = if resolved.monospace || app.grid_monospace {
                    pal.fonts.mono_font()
                } else {
                    pal.fonts.body_font()
                };
                let tw =
                    ui.fonts(|f| f.layout_no_wrap(txt, font, pal.text_primary).size().x) + 18.0;
                max_w = max_w.max(tw);
            }
        }
    }
    let w = max_w.clamp(64.0, 460.0);
    app.set_column_width(field_id, w);
}

pub(super) fn reorder_column(
    app: &mut EditorApp,
    type_id: TypeId,
    moved_fid: FieldId,
    target_fid: FieldId,
) {
    let Some(td) = app.document.schema.type_def(type_id) else {
        return;
    };
    let mut order: Vec<FieldId> = td.fields.iter().map(|f| f.id).collect();
    if let (Some(from_i), Some(to_i)) = (
        order.iter().position(|id| *id == moved_fid),
        order.iter().position(|id| *id == target_fid),
    ) {
        let item = order.remove(from_i);
        order.insert(to_i, item);
        let lbl = app.t().messages.op_reorder_cols.clone();
        app.apply_op(
            Operation::Schema(SchemaOp::ReorderFields {
                type_id,
                new_order: order,
            }),
            &lbl,
        );
    }
}

pub(super) fn draw_column_group_band(rctx: &mut GridRenderContext<'_>, band_rect: egui::Rect) {
    let GridRenderContext {
        ui,
        app,
        pal,
        body_rect,
        overlay_open,
        grid_layer_id,
        ..
    } = rctx;
    let body_rect = *body_rect;
    let overlay_open = *overlay_open;
    let grid_layer_id = *grid_layer_id;
    let pal = *pal;
    let painter = ui.painter().with_clip_rect(band_rect);
    painter.rect_filled(band_rect, egui::CornerRadius::ZERO, pal.margin_bg);
    painter.line_segment(
        [band_rect.left_bottom(), band_rect.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );

    let spans = app.layout.columns.column_groups.clone();
    let mut toggle_gid = None;
    let mut toggle_summary_gid = None;
    for span in &spans {
        let sx = body_rect.left() + span.x - app.scroll_x;
        let row_y = band_rect.top() + ((span.depth.saturating_sub(1)) as f32) * GROUP_BAND_ROW_H;
        let g_rect = egui::Rect::from_min_size(
            egui::pos2(sx, row_y),
            egui::vec2(span.width.max(16.0), GROUP_BAND_ROW_H),
        );
        if g_rect.right() < band_rect.left() || g_rect.left() > band_rect.right() {
            continue;
        }
        let btn_x = if span.summary_on_left {
            g_rect.left() + 2.0
        } else {
            (g_rect.right() - 15.0).max(g_rect.left() + 2.0)
        };
        let btn_rect = egui::Rect::from_min_size(
            egui::pos2(btn_x, g_rect.center().y - 6.5),
            egui::vec2(13.0, 13.0),
        );
        // Linha do colchete
        if !span.collapsed && g_rect.width() > 22.0 {
            let line_y = g_rect.center().y;
            let x_a = if span.summary_on_left {
                btn_rect.right() + 2.0
            } else {
                g_rect.left() + 4.0
            };
            let x_b = if span.summary_on_left {
                g_rect.right() - 4.0
            } else {
                btn_rect.left() - 2.0
            };
            if x_b > x_a {
                painter.line_segment(
                    [egui::pos2(x_a, line_y), egui::pos2(x_b, line_y)],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                let end_tick_x = if span.summary_on_left { x_b } else { x_a };
                painter.line_segment(
                    [
                        egui::pos2(end_tick_x, line_y),
                        egui::pos2(end_tick_x, g_rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
            }
        }
        painter.rect(
            btn_rect,
            egui::CornerRadius::same(2),
            if span.collapsed {
                pal.accent_soft
            } else {
                pal.band_even
            },
            egui::Stroke::new(
                1.0_f32,
                if span.collapsed {
                    pal.accent
                } else {
                    pal.ribbon_border
                },
            ),
            egui::StrokeKind::Inside,
        );
        let sym = if span.collapsed { "+" } else { "−" };
        painter.text(
            btn_rect.center(),
            egui::Align2::CENTER_CENTER,
            sym,
            pal.fonts.small_font(),
            if span.collapsed {
                pal.text_accent
            } else {
                pal.text_primary
            },
        );
        if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if btn_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    toggle_gid = Some(span.group_id);
                }
            }
        }
        if !overlay_open && ui.input(|i| i.pointer.secondary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if g_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    toggle_summary_gid = Some(span.group_id);
                }
            }
        }
    }

    if let Some(gid) = toggle_gid {
        app.view.toggle_column_group(gid);
        app.view_dirty = true;
        app.rebuild_view_and_layout();
    }
    if let Some(gid) = toggle_summary_gid {
        app.toggle_group_summary_side(gid);
    }

    // Botões de nível `1 2 3…` no canto esquerdo de cada bloco com grupos (R67)
    let mut level_action: Option<(TypeId, usize)> = None;
    for blk in &app.layout.columns.blocks {
        let max_d = app
            .layout
            .columns
            .column_groups
            .iter()
            .filter(|g| g.type_id == blk.type_id)
            .map(|g| g.depth)
            .max()
            .unwrap_or(0);
        if max_d == 0 || blk.collapsed {
            continue;
        }
        let bx = body_rect.left() + blk.x - app.scroll_x + 4.0;
        for lvl in 1..=(max_d + 1).min(5) {
            let lr = egui::Rect::from_min_size(
                egui::pos2(bx + ((lvl - 1) as f32) * 15.0, band_rect.top() + 2.0),
                egui::vec2(13.0, 14.0),
            );
            if lr.right() > band_rect.right() || lr.left() < band_rect.left() {
                continue;
            }
            painter.rect(
                lr,
                egui::CornerRadius::same(2),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            painter.text(
                lr.center(),
                egui::Align2::CENTER_CENTER,
                lvl.to_string(),
                pal.fonts.small_font(),
                pal.text_muted,
            );
            if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if lr.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                        level_action = Some((blk.type_id, lvl));
                    }
                }
            }
        }
    }
    if let Some((tid, lvl)) = level_action {
        app.view
            .set_column_groups_to_level(&app.document.schema, Some(tid), lvl);
        app.view_dirty = true;
        app.rebuild_view_and_layout();
    }
}

pub(super) fn draw_inline_header_editor(
    ctx: &egui::Context,
    app: &mut EditorApp,
    pal: &Palette,
    rect: egui::Rect,
) {
    let Some(mut hr) = app.header_rename.take() else {
        return;
    };
    let mut commit_stay = false;
    let mut commit_next = false;
    let mut cancel = false;
    let has_err = hr.error_msg.is_some();

    egui::Area::new(egui::Id::new("header_rename_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let stroke_col = if has_err { pal.invalid_fg } else { pal.accent };
            egui::Frame::new()
                .fill(pal.band_even)
                .stroke(egui::Stroke::new(1.6_f32, stroke_col))
                .inner_margin(egui::Margin::ZERO)
                .show(ui, |ui| {
                    let out = egui::TextEdit::singleline(&mut hr.buffer)
                        .desired_width((rect.width() - 4.0).max(72.0))
                        .frame(false)
                        .show(ui);
                    if hr.request_focus {
                        out.response.request_focus();
                        hr.request_focus = false;
                    }
                    if hr.select_all {
                        let len = hr.buffer.chars().count();
                        let mut state = out.state;
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(len),
                            )));
                        state.store(ctx, out.response.id);
                        hr.select_all = false;
                    }
                    if out.response.changed() {
                        hr.error_msg = None;
                    }
                    if out.response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
                        commit_next = true;
                    } else if out.response.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        commit_stay = true;
                    } else if out.response.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        cancel = true;
                    } else if out.response.lost_focus() {
                        commit_stay = true;
                    }
                });
            if let Some(err) = &hr.error_msg {
                egui::Frame::new()
                    .fill(pal.invalid_bg)
                    .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(err)
                                .size(pal.fonts.small)
                                .color(pal.invalid_fg),
                        );
                    });
            }
        });

    if cancel {
        app.header_rename = Some(hr);
        app.cancel_inline_header_edit();
    } else if commit_next {
        app.header_rename = Some(hr);
        let _ = app.commit_inline_header_edit(true);
    } else if commit_stay {
        app.header_rename = Some(hr);
        let _ = app.commit_inline_header_edit(false);
    } else {
        app.header_rename = Some(hr);
    }
}
