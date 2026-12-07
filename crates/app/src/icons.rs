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

//! Ícones vetoriais nativos desenhados via `egui::Painter` (nítidos em qualquer DPI).
//!
//! Evita dependência de fontes de ícones externas ou sprites rasterizados na Ribbon e
//! menus, desenhando primitivas geométricas alinhadas à grade de pixels.

use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Icon {
    Save,
    Undo,
    Redo,
    Globe,
    Theme,
    Minimize,
    Maximize,
    Restore,
    Close,
    FileNew,
    FolderOpen,
    ImportExport,
    Copy,
    Paste,
    ClearFormat,
    AlignLeft,
    AlignCenter,
    AlignRight,
    WrapText,
    CollapseAll,
    ExpandAll,
    Sigma,
    Filter,
    FilterClear,
    MoreDots,
    ChevronDown,
    ChevronRight,
    SortAsc,
    SortDesc,
    Plus,
    Warning,
    Info,
    ResizeVertical,
    ResizeHorizontal,
    Eye,
    EyeOff,
    Search,
    Palette,
    Scissors,
    SortAZ,
    SortZA,
    Eraser,
    EraserBrush,
    ColumnGear,
    Pencil,
    ColumnPlus,
    BlocksPlus,
    ArrowUp,
    ArrowDown,
    ArrowNested,
    DashedRect,
    FitContent,
    Trash,
    ImportSheet,
    ExportSheet,
    GripDots,
    GroupCols,
    UngroupCols,
    Check,
    CheckIndeterminate,
    QuestionMark,
    ExternalLink,
    Percent,
    DecimalInc,
    DecimalDec,
    LinkChain,
    CheckboxChecked,
    CheckboxUnchecked,
    Clock,
    Fx,
}

#[inline]
fn pt(r: Rect, nx: f32, ny: f32) -> Pos2 {
    pos2(r.left() + nx * r.width(), r.top() + ny * r.height())
}

pub fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height()).max(4.0);
    let r = Rect::from_center_size(rect.center(), vec2(side, side));
    let sw = (side / 13.5).clamp(1.2, 2.2);
    let stroke = Stroke::new(sw, color);
    let thin = Stroke::new((sw * 0.85).max(1.0), color);

    match icon {
        Icon::Save => {
            let body = [
                pt(r, 0.18, 0.16),
                pt(r, 0.68, 0.16),
                pt(r, 0.84, 0.32),
                pt(r, 0.84, 0.84),
                pt(r, 0.18, 0.84),
            ];
            painter.add(Shape::closed_line(body.to_vec(), stroke));
            let top_slot = Rect::from_min_max(pt(r, 0.32, 0.16), pt(r, 0.62, 0.38));
            painter.rect_stroke(top_slot, CornerRadius::ZERO, thin, StrokeKind::Middle);
            let bot_slot = Rect::from_min_max(pt(r, 0.30, 0.56), pt(r, 0.72, 0.84));
            painter.rect_stroke(bot_slot, CornerRadius::ZERO, thin, StrokeKind::Middle);
        }
        Icon::Undo => {
            let arc = [
                pt(r, 0.22, 0.42),
                pt(r, 0.46, 0.28),
                pt(r, 0.72, 0.34),
                pt(r, 0.80, 0.54),
                pt(r, 0.72, 0.74),
                pt(r, 0.44, 0.78),
            ];
            painter.add(Shape::line(arc.to_vec(), stroke));
            painter.line_segment([pt(r, 0.22, 0.42), pt(r, 0.24, 0.20)], stroke);
            painter.line_segment([pt(r, 0.22, 0.42), pt(r, 0.42, 0.46)], stroke);
        }
        Icon::Redo => {
            let arc = [
                pt(r, 0.78, 0.42),
                pt(r, 0.54, 0.28),
                pt(r, 0.28, 0.34),
                pt(r, 0.20, 0.54),
                pt(r, 0.28, 0.74),
                pt(r, 0.56, 0.78),
            ];
            painter.add(Shape::line(arc.to_vec(), stroke));
            painter.line_segment([pt(r, 0.78, 0.42), pt(r, 0.76, 0.20)], stroke);
            painter.line_segment([pt(r, 0.78, 0.42), pt(r, 0.58, 0.46)], stroke);
        }
        Icon::Globe => {
            let radius = side * 0.35;
            painter.circle_stroke(r.center(), radius, stroke);
            painter.line_segment([pt(r, 0.16, 0.50), pt(r, 0.84, 0.50)], thin);
            painter.line_segment([pt(r, 0.50, 0.15), pt(r, 0.50, 0.85)], thin);
            painter.add(Shape::line(
                vec![pt(r, 0.50, 0.16), pt(r, 0.34, 0.50), pt(r, 0.50, 0.84)],
                thin,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.50, 0.16), pt(r, 0.66, 0.50), pt(r, 0.50, 0.84)],
                thin,
            ));
        }
        Icon::Theme => {
            let radius = side * 0.34;
            painter.circle_stroke(r.center(), radius, stroke);
            let mut half = Vec::with_capacity(9);
            for i in 0..=8 {
                let ang = -std::f32::consts::FRAC_PI_2 + (i as f32 / 8.0) * std::f32::consts::PI;
                half.push(pos2(
                    r.center().x + ang.cos() * (radius - 0.5),
                    r.center().y + ang.sin() * (radius - 0.5),
                ));
            }
            painter.add(Shape::convex_polygon(half, color, Stroke::NONE));
        }
        Icon::Minimize => {
            painter.line_segment([pt(r, 0.24, 0.62), pt(r, 0.76, 0.62)], stroke);
        }
        Icon::Maximize => {
            let box_r = Rect::from_min_max(pt(r, 0.24, 0.24), pt(r, 0.76, 0.76));
            painter.rect_stroke(box_r, CornerRadius::ZERO, stroke, StrokeKind::Middle);
        }
        Icon::Restore => {
            let front = Rect::from_min_max(pt(r, 0.22, 0.34), pt(r, 0.66, 0.78));
            painter.rect_stroke(front, CornerRadius::ZERO, stroke, StrokeKind::Middle);
            painter.add(Shape::line(
                vec![
                    pt(r, 0.36, 0.34),
                    pt(r, 0.36, 0.22),
                    pt(r, 0.78, 0.22),
                    pt(r, 0.78, 0.64),
                    pt(r, 0.66, 0.64),
                ],
                thin,
            ));
        }
        Icon::Close => {
            painter.line_segment([pt(r, 0.26, 0.26), pt(r, 0.74, 0.74)], stroke);
            painter.line_segment([pt(r, 0.74, 0.26), pt(r, 0.26, 0.74)], stroke);
        }
        Icon::FileNew => {
            let doc = [
                pt(r, 0.24, 0.14),
                pt(r, 0.60, 0.14),
                pt(r, 0.78, 0.32),
                pt(r, 0.78, 0.86),
                pt(r, 0.24, 0.86),
            ];
            painter.add(Shape::closed_line(doc.to_vec(), stroke));
            painter.add(Shape::line(
                vec![pt(r, 0.60, 0.14), pt(r, 0.60, 0.32), pt(r, 0.78, 0.32)],
                thin,
            ));
            painter.line_segment([pt(r, 0.50, 0.48), pt(r, 0.50, 0.72)], thin);
            painter.line_segment([pt(r, 0.38, 0.60), pt(r, 0.62, 0.60)], thin);
        }
        Icon::FolderOpen => {
            let back = [
                pt(r, 0.14, 0.24),
                pt(r, 0.42, 0.24),
                pt(r, 0.50, 0.34),
                pt(r, 0.84, 0.34),
                pt(r, 0.84, 0.78),
                pt(r, 0.14, 0.78),
            ];
            painter.add(Shape::closed_line(back.to_vec(), stroke));
            painter.line_segment([pt(r, 0.22, 0.50), pt(r, 0.88, 0.50)], thin);
        }
        Icon::ImportExport => {
            // Seta para a direita (em cima)
            painter.line_segment([pt(r, 0.20, 0.34), pt(r, 0.80, 0.34)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.64, 0.20), pt(r, 0.80, 0.34), pt(r, 0.64, 0.48)],
                stroke,
            ));
            // Seta para a esquerda (embaixo)
            painter.line_segment([pt(r, 0.20, 0.68), pt(r, 0.80, 0.68)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.36, 0.54), pt(r, 0.20, 0.68), pt(r, 0.36, 0.82)],
                stroke,
            ));
        }
        Icon::Copy => {
            let front = Rect::from_min_max(pt(r, 0.34, 0.30), pt(r, 0.80, 0.84));
            painter.rect_stroke(front, CornerRadius::same(1), stroke, StrokeKind::Middle);
            painter.add(Shape::line(
                vec![
                    pt(r, 0.34, 0.70),
                    pt(r, 0.20, 0.70),
                    pt(r, 0.20, 0.16),
                    pt(r, 0.66, 0.16),
                    pt(r, 0.66, 0.30),
                ],
                stroke,
            ));
        }
        Icon::Paste => {
            let board = Rect::from_min_max(pt(r, 0.22, 0.24), pt(r, 0.78, 0.86));
            painter.rect_stroke(board, CornerRadius::same(1), stroke, StrokeKind::Middle);
            let clip = Rect::from_min_max(pt(r, 0.36, 0.14), pt(r, 0.64, 0.28));
            painter.rect_stroke(clip, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.34, 0.46), pt(r, 0.66, 0.46)], thin);
            painter.line_segment([pt(r, 0.34, 0.62), pt(r, 0.66, 0.62)], thin);
            painter.line_segment([pt(r, 0.34, 0.74), pt(r, 0.54, 0.74)], thin);
        }
        Icon::ClearFormat => {
            let eraser = [
                pt(r, 0.50, 0.20),
                pt(r, 0.80, 0.48),
                pt(r, 0.46, 0.80),
                pt(r, 0.22, 0.56),
            ];
            painter.add(Shape::closed_line(eraser.to_vec(), stroke));
            painter.line_segment([pt(r, 0.36, 0.40), pt(r, 0.62, 0.64)], thin);
            painter.line_segment([pt(r, 0.46, 0.82), pt(r, 0.84, 0.82)], stroke);
        }
        Icon::AlignLeft => {
            painter.line_segment([pt(r, 0.16, 0.24), pt(r, 0.84, 0.24)], stroke);
            painter.line_segment([pt(r, 0.16, 0.42), pt(r, 0.62, 0.42)], stroke);
            painter.line_segment([pt(r, 0.16, 0.60), pt(r, 0.84, 0.60)], stroke);
            painter.line_segment([pt(r, 0.16, 0.78), pt(r, 0.56, 0.78)], stroke);
        }
        Icon::AlignCenter => {
            painter.line_segment([pt(r, 0.16, 0.24), pt(r, 0.84, 0.24)], stroke);
            painter.line_segment([pt(r, 0.28, 0.42), pt(r, 0.72, 0.42)], stroke);
            painter.line_segment([pt(r, 0.16, 0.60), pt(r, 0.84, 0.60)], stroke);
            painter.line_segment([pt(r, 0.30, 0.78), pt(r, 0.70, 0.78)], stroke);
        }
        Icon::AlignRight => {
            painter.line_segment([pt(r, 0.16, 0.24), pt(r, 0.84, 0.24)], stroke);
            painter.line_segment([pt(r, 0.38, 0.42), pt(r, 0.84, 0.42)], stroke);
            painter.line_segment([pt(r, 0.16, 0.60), pt(r, 0.84, 0.60)], stroke);
            painter.line_segment([pt(r, 0.44, 0.78), pt(r, 0.84, 0.78)], stroke);
        }
        Icon::WrapText => {
            painter.line_segment([pt(r, 0.16, 0.26), pt(r, 0.84, 0.26)], stroke);
            painter.add(Shape::line(
                vec![
                    pt(r, 0.16, 0.50),
                    pt(r, 0.76, 0.50),
                    pt(r, 0.84, 0.60),
                    pt(r, 0.76, 0.72),
                    pt(r, 0.48, 0.72),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.58, 0.62), pt(r, 0.48, 0.72), pt(r, 0.58, 0.82)],
                thin,
            ));
            painter.line_segment([pt(r, 0.16, 0.74), pt(r, 0.36, 0.74)], stroke);
        }
        Icon::CollapseAll => {
            painter.add(Shape::line(
                vec![pt(r, 0.20, 0.26), pt(r, 0.42, 0.50), pt(r, 0.20, 0.74)],
                stroke,
            ));
            painter.line_segment([pt(r, 0.52, 0.32), pt(r, 0.84, 0.32)], stroke);
            painter.line_segment([pt(r, 0.52, 0.52), pt(r, 0.84, 0.52)], stroke);
            painter.line_segment([pt(r, 0.52, 0.72), pt(r, 0.84, 0.72)], stroke);
        }
        Icon::ExpandAll => {
            painter.add(Shape::line(
                vec![pt(r, 0.16, 0.38), pt(r, 0.36, 0.60), pt(r, 0.56, 0.38)],
                stroke,
            ));
            painter.line_segment([pt(r, 0.62, 0.30), pt(r, 0.86, 0.30)], stroke);
            painter.line_segment([pt(r, 0.62, 0.50), pt(r, 0.86, 0.50)], stroke);
            painter.line_segment([pt(r, 0.62, 0.70), pt(r, 0.86, 0.70)], stroke);
        }
        Icon::Sigma => {
            painter.add(Shape::line(
                vec![
                    pt(r, 0.76, 0.26),
                    pt(r, 0.76, 0.20),
                    pt(r, 0.24, 0.20),
                    pt(r, 0.56, 0.50),
                    pt(r, 0.24, 0.80),
                    pt(r, 0.76, 0.80),
                    pt(r, 0.76, 0.74),
                ],
                stroke,
            ));
        }
        Icon::Filter => {
            let funnel = [
                pt(r, 0.16, 0.22),
                pt(r, 0.84, 0.22),
                pt(r, 0.56, 0.52),
                pt(r, 0.56, 0.82),
                pt(r, 0.44, 0.76),
                pt(r, 0.44, 0.52),
            ];
            painter.add(Shape::closed_line(funnel.to_vec(), stroke));
        }
        Icon::FilterClear => {
            let funnel = [
                pt(r, 0.16, 0.22),
                pt(r, 0.82, 0.22),
                pt(r, 0.54, 0.50),
                pt(r, 0.54, 0.76),
                pt(r, 0.42, 0.72),
                pt(r, 0.42, 0.50),
            ];
            painter.add(Shape::closed_line(funnel.to_vec(), thin));
            painter.line_segment([pt(r, 0.66, 0.64), pt(r, 0.86, 0.84)], stroke);
            painter.line_segment([pt(r, 0.86, 0.64), pt(r, 0.66, 0.84)], stroke);
        }
        Icon::MoreDots => {
            let dot_r = (side * 0.085).max(1.4);
            painter.circle_filled(pt(r, 0.24, 0.50), dot_r, color);
            painter.circle_filled(pt(r, 0.50, 0.50), dot_r, color);
            painter.circle_filled(pt(r, 0.76, 0.50), dot_r, color);
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(
                vec![pt(r, 0.22, 0.36), pt(r, 0.50, 0.66), pt(r, 0.78, 0.36)],
                stroke,
            ));
        }
        Icon::ChevronRight => {
            painter.add(Shape::line(
                vec![pt(r, 0.36, 0.22), pt(r, 0.66, 0.50), pt(r, 0.36, 0.78)],
                stroke,
            ));
        }
        Icon::SortAsc => {
            painter.line_segment([pt(r, 0.50, 0.80), pt(r, 0.50, 0.20)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.28, 0.42), pt(r, 0.50, 0.20), pt(r, 0.72, 0.42)],
                stroke,
            ));
        }
        Icon::SortDesc => {
            painter.line_segment([pt(r, 0.50, 0.20), pt(r, 0.50, 0.80)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.28, 0.58), pt(r, 0.50, 0.80), pt(r, 0.72, 0.58)],
                stroke,
            ));
        }
        Icon::Plus => {
            painter.line_segment([pt(r, 0.50, 0.22), pt(r, 0.50, 0.78)], stroke);
            painter.line_segment([pt(r, 0.22, 0.50), pt(r, 0.78, 0.50)], stroke);
        }
        Icon::Warning => {
            let tri = [pt(r, 0.50, 0.16), pt(r, 0.86, 0.82), pt(r, 0.14, 0.82)];
            painter.add(Shape::closed_line(tri.to_vec(), stroke));
            painter.line_segment([pt(r, 0.50, 0.40), pt(r, 0.50, 0.60)], stroke);
            painter.circle_filled(pt(r, 0.50, 0.71), (sw * 0.65).max(1.0), color);
        }
        Icon::Info => {
            painter.circle_stroke(r.center(), side * 0.36, stroke);
            painter.circle_filled(pt(r, 0.50, 0.34), (sw * 0.65).max(1.0), color);
            painter.line_segment([pt(r, 0.50, 0.46), pt(r, 0.50, 0.70)], stroke);
        }
        Icon::ResizeVertical => {
            painter.line_segment([pt(r, 0.50, 0.16), pt(r, 0.50, 0.84)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.30, 0.32), pt(r, 0.50, 0.14), pt(r, 0.70, 0.32)],
                thin,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.30, 0.68), pt(r, 0.50, 0.86), pt(r, 0.70, 0.68)],
                thin,
            ));
        }
        Icon::ResizeHorizontal => {
            painter.line_segment([pt(r, 0.16, 0.50), pt(r, 0.84, 0.50)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.32, 0.30), pt(r, 0.14, 0.50), pt(r, 0.32, 0.70)],
                thin,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.68, 0.30), pt(r, 0.86, 0.50), pt(r, 0.68, 0.70)],
                thin,
            ));
        }
        Icon::Eye => {
            painter.add(Shape::line(
                vec![
                    pt(r, 0.14, 0.50),
                    pt(r, 0.36, 0.28),
                    pt(r, 0.64, 0.28),
                    pt(r, 0.86, 0.50),
                    pt(r, 0.64, 0.72),
                    pt(r, 0.36, 0.72),
                    pt(r, 0.14, 0.50),
                ],
                thin,
            ));
            painter.circle_filled(r.center(), (side * 0.12).max(1.5), color);
        }
        Icon::EyeOff => {
            painter.add(Shape::line(
                vec![
                    pt(r, 0.14, 0.50),
                    pt(r, 0.36, 0.30),
                    pt(r, 0.64, 0.30),
                    pt(r, 0.86, 0.50),
                ],
                thin,
            ));
            painter.line_segment([pt(r, 0.20, 0.80), pt(r, 0.80, 0.20)], stroke);
        }
        Icon::Search => {
            let center = pt(r, 0.42, 0.42);
            painter.circle_stroke(center, side * 0.24, stroke);
            painter.line_segment([pt(r, 0.60, 0.60), pt(r, 0.84, 0.84)], stroke);
        }
        Icon::Palette => {
            painter.circle_stroke(r.center(), side * 0.34, stroke);
            let dot_r = (side * 0.065).max(1.1);
            painter.circle_filled(pt(r, 0.36, 0.42), dot_r, color);
            painter.circle_filled(pt(r, 0.52, 0.32), dot_r, color);
            painter.circle_filled(pt(r, 0.64, 0.46), dot_r, color);
            painter.circle_filled(pt(r, 0.44, 0.62), dot_r, color);
        }
        Icon::Scissors => {
            painter.circle_stroke(pt(r, 0.28, 0.68), side * 0.12, thin);
            painter.circle_stroke(pt(r, 0.28, 0.32), side * 0.12, thin);
            painter.line_segment([pt(r, 0.38, 0.60), pt(r, 0.80, 0.26)], stroke);
            painter.line_segment([pt(r, 0.38, 0.40), pt(r, 0.80, 0.74)], stroke);
        }
        Icon::SortAZ | Icon::SortZA => {
            let asc = matches!(icon, Icon::SortAZ);
            // Seta vertical à esquerda
            painter.line_segment([pt(r, 0.26, 0.18), pt(r, 0.26, 0.82)], stroke);
            if asc {
                painter.add(Shape::line(
                    vec![pt(r, 0.14, 0.68), pt(r, 0.26, 0.82), pt(r, 0.38, 0.68)],
                    thin,
                ));
            } else {
                painter.add(Shape::line(
                    vec![pt(r, 0.14, 0.32), pt(r, 0.26, 0.18), pt(r, 0.38, 0.32)],
                    thin,
                ));
            }
            // Letras geométricas A e Z estilizadas à direita
            let top_a = asc;
            let (ay0, ay1, zy0, zy1) = if top_a {
                (0.20, 0.44, 0.56, 0.80)
            } else {
                (0.56, 0.80, 0.20, 0.44)
            };
            // 'A'
            painter.add(Shape::line(
                vec![pt(r, 0.54, ay1), pt(r, 0.68, ay0), pt(r, 0.82, ay1)],
                thin,
            ));
            painter.line_segment(
                [
                    pt(r, 0.59, (ay0 + ay1) * 0.55),
                    pt(r, 0.77, (ay0 + ay1) * 0.55),
                ],
                thin,
            );
            // 'Z'
            painter.add(Shape::line(
                vec![
                    pt(r, 0.54, zy0),
                    pt(r, 0.82, zy0),
                    pt(r, 0.54, zy1),
                    pt(r, 0.82, zy1),
                ],
                thin,
            ));
        }
        Icon::Eraser | Icon::EraserBrush => {
            let poly = vec![
                pt(r, 0.18, 0.62),
                pt(r, 0.54, 0.22),
                pt(r, 0.82, 0.46),
                pt(r, 0.48, 0.84),
                pt(r, 0.24, 0.84),
            ];
            painter.add(Shape::closed_line(poly, stroke));
            painter.line_segment([pt(r, 0.36, 0.42), pt(r, 0.64, 0.66)], thin);
            painter.line_segment([pt(r, 0.24, 0.84), pt(r, 0.86, 0.84)], thin);
            if matches!(icon, Icon::EraserBrush) {
                painter.circle_filled(pt(r, 0.78, 0.24), (side * 0.08).max(1.4), color);
            }
        }
        Icon::ColumnGear => {
            let col_r = Rect::from_min_max(pt(r, 0.16, 0.16), pt(r, 0.56, 0.84));
            painter.rect_stroke(col_r, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.16, 0.36), pt(r, 0.56, 0.36)], thin);
            let gc = pt(r, 0.74, 0.68);
            painter.circle_stroke(gc, side * 0.14, thin);
            painter.circle_filled(gc, (side * 0.05).max(1.0), color);
        }
        Icon::Pencil => {
            painter.line_segment([pt(r, 0.20, 0.80), pt(r, 0.72, 0.28)], stroke);
            painter.line_segment([pt(r, 0.64, 0.20), pt(r, 0.80, 0.36)], stroke);
            painter.line_segment([pt(r, 0.18, 0.82), pt(r, 0.30, 0.78)], thin);
            painter.line_segment([pt(r, 0.18, 0.82), pt(r, 0.22, 0.70)], thin);
        }
        Icon::ColumnPlus => {
            let col_r = Rect::from_min_max(pt(r, 0.16, 0.18), pt(r, 0.56, 0.82));
            painter.rect_stroke(col_r, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.16, 0.38), pt(r, 0.56, 0.38)], thin);
            painter.line_segment([pt(r, 0.64, 0.66), pt(r, 0.88, 0.66)], stroke);
            painter.line_segment([pt(r, 0.76, 0.54), pt(r, 0.76, 0.78)], stroke);
        }
        Icon::BlocksPlus => {
            let b1 = Rect::from_min_max(pt(r, 0.14, 0.18), pt(r, 0.46, 0.66));
            let b2 = Rect::from_min_max(pt(r, 0.52, 0.18), pt(r, 0.84, 0.46));
            painter.rect_stroke(b1, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.rect_stroke(b2, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.60, 0.68), pt(r, 0.86, 0.68)], stroke);
            painter.line_segment([pt(r, 0.73, 0.55), pt(r, 0.73, 0.81)], stroke);
        }
        Icon::ArrowUp => {
            painter.line_segment([pt(r, 0.50, 0.82), pt(r, 0.50, 0.22)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.26, 0.44), pt(r, 0.50, 0.20), pt(r, 0.74, 0.44)],
                stroke,
            ));
        }
        Icon::ArrowDown => {
            painter.line_segment([pt(r, 0.50, 0.18), pt(r, 0.50, 0.78)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.26, 0.56), pt(r, 0.50, 0.80), pt(r, 0.74, 0.56)],
                stroke,
            ));
        }
        Icon::ArrowNested => {
            painter.add(Shape::line(
                vec![pt(r, 0.26, 0.20), pt(r, 0.26, 0.64), pt(r, 0.78, 0.64)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.62, 0.48), pt(r, 0.80, 0.64), pt(r, 0.62, 0.80)],
                stroke,
            ));
        }
        Icon::DashedRect => {
            for (x0, x1) in [(0.18, 0.34), (0.44, 0.60), (0.70, 0.82)] {
                painter.line_segment([pt(r, x0, 0.22), pt(r, x1, 0.22)], thin);
                painter.line_segment([pt(r, x0, 0.78), pt(r, x1, 0.78)], thin);
            }
            for (y0, y1) in [(0.22, 0.38), (0.62, 0.78)] {
                painter.line_segment([pt(r, 0.18, y0), pt(r, 0.18, y1)], thin);
                painter.line_segment([pt(r, 0.82, y0), pt(r, 0.82, y1)], thin);
            }
        }
        Icon::FitContent => {
            painter.line_segment([pt(r, 0.14, 0.18), pt(r, 0.14, 0.82)], stroke);
            painter.line_segment([pt(r, 0.86, 0.18), pt(r, 0.86, 0.82)], stroke);
            painter.line_segment([pt(r, 0.26, 0.50), pt(r, 0.74, 0.50)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.38, 0.36), pt(r, 0.24, 0.50), pt(r, 0.38, 0.64)],
                thin,
            ));
            painter.add(Shape::line(
                vec![pt(r, 0.62, 0.36), pt(r, 0.76, 0.50), pt(r, 0.62, 0.64)],
                thin,
            ));
        }
        Icon::Trash => {
            painter.line_segment([pt(r, 0.20, 0.28), pt(r, 0.80, 0.28)], stroke);
            painter.line_segment([pt(r, 0.38, 0.18), pt(r, 0.62, 0.18)], thin);
            let body = Rect::from_min_max(pt(r, 0.26, 0.28), pt(r, 0.74, 0.84));
            painter.rect_stroke(body, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.42, 0.42), pt(r, 0.42, 0.74)], thin);
            painter.line_segment([pt(r, 0.58, 0.42), pt(r, 0.58, 0.74)], thin);
        }
        Icon::ImportSheet => {
            let box_r = Rect::from_min_max(pt(r, 0.36, 0.18), pt(r, 0.86, 0.82));
            painter.rect_stroke(box_r, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.12, 0.50), pt(r, 0.62, 0.50)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.46, 0.36), pt(r, 0.64, 0.50), pt(r, 0.46, 0.64)],
                thin,
            ));
        }
        Icon::ExportSheet => {
            let box_r = Rect::from_min_max(pt(r, 0.14, 0.18), pt(r, 0.64, 0.82));
            painter.rect_stroke(box_r, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.40, 0.50), pt(r, 0.88, 0.50)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.72, 0.36), pt(r, 0.88, 0.50), pt(r, 0.72, 0.64)],
                thin,
            ));
        }
        Icon::GripDots => {
            let dr = (side * 0.065).max(1.1);
            for gx in [0.36, 0.64] {
                for gy in [0.24, 0.50, 0.76] {
                    painter.circle_filled(pt(r, gx, gy), dr, color);
                }
            }
        }
        Icon::GroupCols => {
            let c1 = Rect::from_min_max(pt(r, 0.18, 0.36), pt(r, 0.48, 0.82));
            let c2 = Rect::from_min_max(pt(r, 0.52, 0.36), pt(r, 0.82, 0.82));
            painter.rect_stroke(c1, CornerRadius::ZERO, thin, StrokeKind::Middle);
            painter.rect_stroke(c2, CornerRadius::ZERO, thin, StrokeKind::Middle);
            painter.add(Shape::line(
                vec![
                    pt(r, 0.24, 0.26),
                    pt(r, 0.24, 0.16),
                    pt(r, 0.76, 0.16),
                    pt(r, 0.76, 0.26),
                ],
                stroke,
            ));
        }
        Icon::UngroupCols => {
            let c1 = Rect::from_min_max(pt(r, 0.16, 0.40), pt(r, 0.44, 0.82));
            let c2 = Rect::from_min_max(pt(r, 0.56, 0.40), pt(r, 0.84, 0.82));
            painter.rect_stroke(c1, CornerRadius::ZERO, thin, StrokeKind::Middle);
            painter.rect_stroke(c2, CornerRadius::ZERO, thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.28, 0.16), pt(r, 0.72, 0.28)], thin);
            painter.line_segment([pt(r, 0.72, 0.16), pt(r, 0.28, 0.28)], thin);
        }
        Icon::Check => {
            painter.add(Shape::line(
                vec![pt(r, 0.20, 0.52), pt(r, 0.42, 0.74), pt(r, 0.82, 0.26)],
                stroke,
            ));
        }
        Icon::CheckIndeterminate => {
            painter.line_segment([pt(r, 0.22, 0.50), pt(r, 0.78, 0.50)], stroke);
        }
        Icon::QuestionMark => {
            painter.circle_stroke(r.center(), side * 0.40, thin);
            painter.add(Shape::line(
                vec![
                    pt(r, 0.38, 0.36),
                    pt(r, 0.44, 0.27),
                    pt(r, 0.58, 0.27),
                    pt(r, 0.64, 0.38),
                    pt(r, 0.50, 0.50),
                    pt(r, 0.50, 0.60),
                ],
                thin,
            ));
            painter.circle_filled(pt(r, 0.50, 0.73), (side * 0.06).max(1.2), color);
        }
        Icon::ExternalLink => {
            let box_r = Rect::from_min_max(pt(r, 0.18, 0.34), pt(r, 0.66, 0.82));
            painter.rect_stroke(box_r, CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.line_segment([pt(r, 0.46, 0.54), pt(r, 0.82, 0.18)], stroke);
            painter.add(Shape::line(
                vec![pt(r, 0.56, 0.18), pt(r, 0.82, 0.18), pt(r, 0.82, 0.44)],
                thin,
            ));
        }
        Icon::Percent => {
            painter.circle_stroke(pt(r, 0.30, 0.30), side * 0.12, thin);
            painter.circle_stroke(pt(r, 0.70, 0.70), side * 0.12, thin);
            painter.line_segment([pt(r, 0.22, 0.78), pt(r, 0.78, 0.22)], stroke);
        }
        Icon::DecimalInc => {
            painter.line_segment([pt(r, 0.16, 0.34), pt(r, 0.82, 0.34)], thin);
            painter.add(Shape::line(
                vec![pt(r, 0.28, 0.22), pt(r, 0.14, 0.34), pt(r, 0.28, 0.46)],
                thin,
            ));
            painter.circle_filled(pt(r, 0.28, 0.76), (side * 0.05).max(1.0), color);
            let z = Rect::from_center_size(pt(r, 0.50, 0.66), vec2(side * 0.18, side * 0.26));
            painter.rect_stroke(z, CornerRadius::same(1), thin, StrokeKind::Middle);
            let z2 = Rect::from_center_size(pt(r, 0.76, 0.66), vec2(side * 0.18, side * 0.26));
            painter.rect_stroke(z2, CornerRadius::same(1), thin, StrokeKind::Middle);
        }
        Icon::DecimalDec => {
            painter.line_segment([pt(r, 0.16, 0.34), pt(r, 0.82, 0.34)], thin);
            painter.add(Shape::line(
                vec![pt(r, 0.70, 0.22), pt(r, 0.84, 0.34), pt(r, 0.70, 0.46)],
                thin,
            ));
            painter.circle_filled(pt(r, 0.34, 0.68), (side * 0.05).max(1.0), color);
            let z = Rect::from_center_size(pt(r, 0.58, 0.66), vec2(side * 0.18, side * 0.26));
            painter.rect_stroke(z, CornerRadius::same(1), thin, StrokeKind::Middle);
        }
        Icon::LinkChain => {
            let l1 = Rect::from_min_max(pt(r, 0.18, 0.42), pt(r, 0.58, 0.78));
            let l2 = Rect::from_min_max(pt(r, 0.42, 0.22), pt(r, 0.82, 0.58));
            painter.rect_stroke(l1, CornerRadius::same(3), thin, StrokeKind::Middle);
            painter.rect_stroke(l2, CornerRadius::same(3), thin, StrokeKind::Middle);
        }
        Icon::CheckboxChecked => {
            let b = Rect::from_min_max(pt(r, 0.18, 0.18), pt(r, 0.82, 0.82));
            painter.rect_stroke(b, CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.add(Shape::line(
                vec![pt(r, 0.30, 0.52), pt(r, 0.45, 0.68), pt(r, 0.72, 0.34)],
                stroke,
            ));
        }
        Icon::CheckboxUnchecked => {
            let b = Rect::from_min_max(pt(r, 0.18, 0.18), pt(r, 0.82, 0.82));
            painter.rect_stroke(b, CornerRadius::same(2), thin, StrokeKind::Middle);
        }
        Icon::Clock => {
            painter.circle_stroke(r.center(), side * 0.36, thin);
            painter.line_segment([r.center(), pt(r, 0.50, 0.28)], thin);
            painter.line_segment([r.center(), pt(r, 0.68, 0.54)], thin);
        }
        Icon::Fx => {
            // Haste itálica do 'f' + traço transversal + 'x' subscrito vetorial (nunca Unicode).
            painter.add(Shape::line(
                vec![
                    pt(r, 0.54, 0.20),
                    pt(r, 0.42, 0.20),
                    pt(r, 0.34, 0.50),
                    pt(r, 0.26, 0.80),
                    pt(r, 0.16, 0.80),
                ],
                stroke,
            ));
            painter.line_segment([pt(r, 0.22, 0.45), pt(r, 0.48, 0.45)], thin);
            painter.line_segment([pt(r, 0.54, 0.52), pt(r, 0.84, 0.82)], thin);
            painter.line_segment([pt(r, 0.84, 0.52), pt(r, 0.54, 0.82)], thin);
        }
    }
}
