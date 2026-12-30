/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * Copyright (C) 2026 Ilton Salvador
 *
 * Editor-only client bridge, declarative v2 inspector, and palette configuration screen
 * (never embedded into exported standalone HTML).
 */

(function () {
  "use strict";

  const SESSION_KEY = "nestor_dash_session_token";
  const MAX_UNDO = 100;
  const ROW_STEP_PX = 68;
  const PALETTE_EXPORT_SCHEMA = "nestor-dashboard-palette";
  const PALETTE_EXPORT_VERSION = 1;

  const titleEl = document.getElementById("editor-sheet-title");
  const statusBadge = document.getElementById("conn-status");
  const staleBadge = document.getElementById("stale-badge");
  const banner = document.getElementById("editor-banner");
  const viewerHost = document.getElementById("viewer-host");
  const inspectorTitleEl = document.getElementById("inspector-title");
  const inspectorBody = document.getElementById("inspector-body");
  const btnAddKpi = document.getElementById("btn-add-kpi");
  const btnAddBar = document.getElementById("btn-add-bar");
  const btnAddTable = document.getElementById("btn-add-table");
  const btnAddGantt = document.getElementById("btn-add-gantt");
  const btnAddCatalog = document.getElementById("btn-add-catalog");
  const addCatalogMenu = document.getElementById("add-catalog-menu");
  const btnUndo = document.getElementById("btn-undo");
  const btnRedo = document.getElementById("btn-redo");
  const lblRespectFilter = document.getElementById("lbl-respect-filter");
  const txtRespectFilter = document.getElementById("txt-respect-filter");
  const chkRespectFilter = document.getElementById("chk-respect-filter");
  const btnToggleDecal = document.getElementById("btn-toggle-decal");
  const btnPalettes = document.getElementById("btn-palettes");
  const btnSaveDoc = document.getElementById("btn-save-doc");
  const btnExportHtml = document.getElementById("btn-export-html");
  const pingBtn = document.getElementById("btn-ping-host");
  const exportModal = document.getElementById("export-modal");
  const exportModalTitle = document.getElementById("export-modal-title");
  const exportPreflightBody = document.getElementById("export-preflight-body");
  const btnExportCancel = document.getElementById("btn-export-cancel");
  const btnExportConfirm = document.getElementById("btn-export-confirm");
  const paletteModal = document.getElementById("palette-modal");
  const paletteModalTitle = document.getElementById("palette-modal-title");
  const paletteModalBody = document.getElementById("palette-modal-body");
  const btnPaletteClose = document.getElementById("btn-palette-close");

  let uiStrings = {};
  (function loadInitialStrings() {
    const el = document.getElementById("nestor-editor-i18n");
    if (el && el.textContent) {
      try {
        uiStrings = JSON.parse(el.textContent);
      } catch (_) {}
    }
  })();

  function t(key) {
    let out = typeof uiStrings[key] === "string" ? uiStrings[key] : key;
    for (let i = 1; i < arguments.length; i += 1) {
      out = out.replace("{" + (i - 1) + "}", String(arguments[i]));
    }
    return out;
  }

  function viewerApi() {
    return window.NestorDashboardViewer || null;
  }

  function defaultPaletteClone() {
    const api = viewerApi();
    return deepClone(api && api.DEFAULT_PALETTE ? api.DEFAULT_PALETTE : {
      id: "nestor-default",
      name: "Nestor Padrão",
      builtin: true,
      light: {
        background: "#F3F5F8",
        surface: "#FFFFFF",
        text: "#1B2430",
        accent: "#0072B2",
        positive: "#007A59",
        negative: "#C43E1C",
        neutral: "#5C6773",
        series: ["#0072B2", "#D55E00", "#007A59", "#A6529A", "#9A6B00", "#2B7FA8", "#6B5B95", "#5C6773"],
        scales: { sequential: ["#E6F0F8", "#5B9BD5", "#0B4F7C"], diverging: ["#0072B2", "#E2E8F0", "#D55E00"] },
      },
      dark: {
        background: "#14181F",
        surface: "#1D232E",
        text: "#EDF2F7",
        accent: "#56B4E9",
        positive: "#34C79B",
        negative: "#F27D63",
        neutral: "#9AA5B4",
        series: ["#56B4E9", "#E69F00", "#34C79B", "#E091C3", "#F0E442", "#7EA8F8", "#F27D63", "#9AA5B4"],
        scales: { sequential: ["#1E3448", "#3B82B6", "#9BD4F5"], diverging: ["#56B4E9", "#2C3545", "#E69F00"] },
      },
    });
  }

  let ws = null;
  let sessionToken = null;
  let hostClosed = false;
  let pingSeq = 0;
  let snapshotAbort = null;
  let connStateKey = "status_initializing";
  let connStateKind = "warn";

  let currentContext = null;
  let currentSchema = null;
  let isMultiSheet = false;
  let availableSheets = [];
  let currentDashboard = {
    version: 2,
    title: null,
    grid_columns: 12,
    respect_sheet_filter: false,
    palette: defaultPaletteClone(),
    pages: [],
    assets: [],
    sheet_links: [],
    widgets: [],
  };
  let activePageId = null;
  let paletteLibrary = [defaultPaletteClone()];
  let currentIssues = [];
  let latestPreflight = null;
  let activeStore = null;
  let selectedWidgetId = null;
  let inspectorBlockWarning = null;
  let selections = [];
  const expandedSet = new Map();

  let undoStack = [];
  let redoStack = [];
  let activeSheetIdForHistory = null;

  // Palette modal state
  let paletteSelectedId = null;
  let paletteDraft = null;
  let paletteEditVariant = "light";

  function applyStaticChromeTranslations() {
    if (staleBadge) staleBadge.textContent = t("stale_badge");
    if (btnAddKpi) btnAddKpi.textContent = t("btn_add_kpi");
    if (btnAddBar) btnAddBar.textContent = t("btn_add_bar");
    if (btnAddTable) btnAddTable.textContent = t("btn_add_table");
    if (btnAddGantt) btnAddGantt.textContent = t("btn_add_gantt");
    if (btnAddCatalog) btnAddCatalog.textContent = t("btn_add_catalog");
    renderCatalogMenu();
    if (btnUndo) btnUndo.textContent = t("btn_undo");
    if (btnRedo) btnRedo.textContent = t("btn_redo");
    if (txtRespectFilter) txtRespectFilter.textContent = t("chk_respect_filter");
    if (lblRespectFilter) lblRespectFilter.title = t("chk_respect_filter_tip");
    if (btnToggleDecal) {
      btnToggleDecal.textContent = t("btn_decal_toggle");
      btnToggleDecal.title = t("btn_decal_tooltip");
    }
    if (btnPalettes) btnPalettes.textContent = t("btn_palettes");
    if (btnSaveDoc) btnSaveDoc.textContent = t("btn_save");
    if (btnExportHtml) btnExportHtml.textContent = t("btn_export_html");
    if (pingBtn) pingBtn.textContent = t("btn_ping");
    if (inspectorTitleEl) inspectorTitleEl.textContent = t("inspector_title");
    if (exportModalTitle) exportModalTitle.textContent = t("export_modal_title");
    if (btnExportCancel) btnExportCancel.textContent = t("export_modal_cancel");
    if (btnExportConfirm) btnExportConfirm.textContent = t("export_modal_confirm");
    if (paletteModalTitle) paletteModalTitle.textContent = t("palette_modal_title");
    setStatusKey(connStateKind, connStateKey);
  }

  function deepClone(obj) {
    return JSON.parse(JSON.stringify(obj));
  }

  function newUuidV4() {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return crypto.randomUUID();
    }
    const bytes = new Uint8Array(16);
    if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
      crypto.getRandomValues(bytes);
    } else {
      for (let i = 0; i < 16; i += 1) bytes[i] = Math.floor(Math.random() * 256);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    const hex = Array.from(bytes, function (b) {
      return b.toString(16).padStart(2, "0");
    }).join("");
    return (
      hex.slice(0, 8) + "-" +
      hex.slice(8, 12) + "-" +
      hex.slice(12, 16) + "-" +
      hex.slice(16, 20) + "-" +
      hex.slice(20)
    );
  }

  function setStatusKey(kind, key) {
    connStateKind = kind;
    connStateKey = key;
    if (!statusBadge) return;
    statusBadge.className = "editor-badge " + kind;
    statusBadge.textContent = t(key);
  }

  function setStaleIndicator(isStale) {
    if (!staleBadge) return;
    staleBadge.textContent = t("stale_badge");
    if (isStale) staleBadge.classList.remove("hidden");
    else staleBadge.classList.add("hidden");
  }

  function showBanner(text, kind) {
    if (!banner) return;
    banner.textContent = text;
    banner.className = "editor-banner visible" + (kind ? " " + kind : "");
  }

  function hideBanner() {
    if (!banner) return;
    banner.className = "editor-banner";
    banner.textContent = "";
  }

  function updateUndoButtons() {
    if (btnUndo) btnUndo.disabled = undoStack.length === 0;
    if (btnRedo) btnRedo.disabled = redoStack.length === 0;
  }

  /* ===========================
   * Binding Helpers (v2)
   * =========================== */

  function getBinding(widget, slot) {
    if (!widget || !Array.isArray(widget.bindings)) return null;
    return widget.bindings.find(function (b) { return b.slot === slot; }) || null;
  }

  function getBindings(widget, slot) {
    if (!widget || !Array.isArray(widget.bindings)) return [];
    return widget.bindings.filter(function (b) { return b.slot === slot; });
  }

  function setSingleBinding(widget, slot, bindingOrNull) {
    const rest = (widget.bindings || []).filter(function (b) { return b.slot !== slot && b.slot !== "base_block"; });
    const baseB = (widget.bindings || []).find(function (b) { return b.slot === "base_block"; }) || null;
    if (bindingOrNull) {
      rest.push(bindingOrNull);
    }
    if (baseB && slot !== "base_block") {
      rest.push(baseB);
    }
    widget.bindings = rest;
  }

  function toRustScalarKind(k) {
    const low = String(k || "").toLowerCase();
    if (low === "number") return "Number";
    if (low === "date") return "Date";
    if (low === "boolean") return "Boolean";
    return "Text";
  }

  function makeBinding(slot, typeId, fieldId, acceptedKinds, options, sheetId) {
    const b = { slot, type_id: typeId };
    if (sheetId) b.sheet_id = sheetId;
    if (fieldId) b.field_id = fieldId;
    if (Array.isArray(acceptedKinds) && acceptedKinds.length > 0) {
      b.accepted_kinds = acceptedKinds.map(toRustScalarKind);
    }
    if (options) b.options = options;
    return b;
  }

  function widgetSourceSheetId(widget) {
    if (!isMultiSheet) return null;
    if (widget && Array.isArray(widget.bindings)) {
      const found = widget.bindings.find(function (b) { return Boolean(b.sheet_id); });
      if (found) return found.sheet_id;
    }
    return availableSheets[0] ? availableSheets[0].sheet_id : null;
  }

  function schemaForSheet(sheetId) {
    if (!isMultiSheet) return currentSchema;
    const found =
      availableSheets.find(function (s) { return s.sheet_id === sheetId; }) ||
      availableSheets[0];
    return found ? found.schema : null;
  }

  function blocksForSheet(sheetId) {
    const sch = schemaForSheet(sheetId);
    return sch && Array.isArray(sch.blocks) ? sch.blocks : [];
  }

  function findBlockSchemaIn(blks, typeId) {
    return blks.find(function (b) { return b.type_id === typeId; });
  }

  function descendantBlocksIn(blks, rootTypeId) {
    const out = [];
    const included = new Set([rootTypeId]);
    for (const b of blks) {
      if (b.type_id === rootTypeId || (b.parent_type_id && included.has(b.parent_type_id))) {
        included.add(b.type_id);
        out.push(b);
      }
    }
    return out;
  }

  function ancestorBlocksIn(blks, baseTypeId) {
    const out = [];
    const visited = new Set();
    let cur = findBlockSchemaIn(blks, baseTypeId);
    let guard = 0;
    while (cur && !visited.has(cur.type_id) && guard <= blks.length) {
      visited.add(cur.type_id);
      out.push(cur);
      cur = cur.parent_type_id ? findBlockSchemaIn(blks, cur.parent_type_id) : null;
      guard += 1;
    }
    return out;
  }

  function isAncestorOrSelfIn(blks, candidateTypeId, baseTypeId) {
    if (!candidateTypeId || !baseTypeId) return false;
    return ancestorBlocksIn(blks, baseTypeId).some(function (b) {
      return b.type_id === candidateTypeId;
    });
  }

  function findFieldInBlocks(blks, typeId, fieldId) {
    if (!typeId || !fieldId) return null;
    const blk = findBlockSchemaIn(blks, typeId);
    if (!blk || !Array.isArray(blk.fields)) return null;
    return blk.fields.find(function (f) { return f.field_id === fieldId; }) || null;
  }

  function resolveBaseTypeId(widget, wBlks) {
    const fallback = wBlks && wBlks[0] ? wBlks[0].type_id : null;
    if (!widget || !Array.isArray(widget.bindings)) return fallback;
    const baseBind = getBinding(widget, "base_block");
    if (baseBind && baseBind.type_id) return baseBind.type_id;
    const wt = widget.widget_type;
    if (wt === "nested_table") {
      const rb = getBinding(widget, "root_block");
      if (rb && rb.type_id) return rb.type_id;
    }
    const primarySlots =
      wt === "gantt"
        ? ["start_date", "end_date", "task", "progress"]
        : wt === "scatter"
          ? ["x", "y", "size", "color"]
          : wt === "filter_list" || wt === "filter_date" || wt === "filter_range"
            ? ["field"]
            : wt === "pivot_table"
              ? ["value", "row_dim", "col_dim"]
              : wt === "heatmap"
                ? ["value", "x", "y"]
                : ["value", "category", "series"];
    for (let i = 0; i < primarySlots.length; i += 1) {
      const b = getBinding(widget, primarySlots[i]);
      if (b && b.type_id) return b.type_id;
    }
    return (widget.bindings[0] && widget.bindings[0].type_id) || fallback;
  }

  function ensureBaseBlockBinding(target, typeId, sheetId) {
    if (!target || !typeId) return;
    target.bindings = (target.bindings || []).filter(function (b) { return b.slot !== "base_block"; });
    target.bindings.push(makeBinding("base_block", typeId, null, [], null, sheetId));
  }

  function encodeDimValue(binding) {
    if (!binding || !binding.type_id || !binding.field_id) return "";
    return binding.type_id + "::" + binding.field_id;
  }

  function decodeDimValue(raw, fallbackTid) {
    if (!raw) return null;
    const idx = String(raw).indexOf("::");
    if (idx < 0) return { typeId: fallbackTid, fieldId: String(raw) };
    return { typeId: String(raw).slice(0, idx), fieldId: String(raw).slice(idx + 2) };
  }

  function makeDimFieldOptions(wBlks, baseTid, kindFilter, emptyLabel) {
    const opts = emptyLabel !== null && emptyLabel !== undefined ? [{ value: "", label: emptyLabel }] : [];
    const chain = ancestorBlocksIn(wBlks, baseTid);
    for (const b of chain) {
      const isAnc = b.type_id !== baseTid;
      for (const f of b.fields || []) {
        if (typeof kindFilter === "function" && !kindFilter(f)) continue;
        opts.push({
          value: b.type_id + "::" + f.field_id,
          label: (isAnc ? b.name + " › " : "") + f.name + (f.is_calculated ? " (fx)" : ""),
        });
      }
    }
    return opts;
  }

  function makeBaseFieldOptions(blk, kindFilter, emptyLabel) {
    const opts = emptyLabel !== null && emptyLabel !== undefined ? [{ value: "", label: emptyLabel }] : [];
    for (const f of (blk && blk.fields) || []) {
      if (typeof kindFilter === "function" && !kindFilter(f)) continue;
      opts.push({
        value: f.field_id,
        label: f.name + (f.is_calculated ? " (fx)" : ""),
      });
    }
    return opts;
  }

  function slotDisplayLabel(wt, slot) {
    if (slot === "category") return t("prop_category_axis");
    if (slot === "sub_category") return t("prop_sub_category");
    if (slot === "series") return t("prop_series_field");
    if (slot === "value") return wt === "kpi" || wt === "gauge_bullet" ? t("prop_field") : t("prop_value");
    if (slot === "target") return t("prop_kpi_target_field");
    if (slot === "sparkline_date") return t("prop_kpi_sparkline_date");
    if (slot === "row_dim") return t("prop_row_dim");
    if (slot === "col_dim") return t("prop_col_dim");
    if (slot === "x") return wt === "heatmap" ? t("prop_heatmap_x") : t("prop_x_field");
    if (slot === "y") return wt === "heatmap" ? t("prop_heatmap_y") : t("prop_y_field");
    if (slot === "size") return t("prop_size_field");
    if (slot === "color") return t("prop_color_field");
    if (slot === "task") return t("prop_gantt_task");
    if (slot === "start_date") return t("prop_gantt_start");
    if (slot === "end_date") return t("prop_gantt_end");
    if (slot === "progress") return t("prop_gantt_progress");
    if (slot === "field") return t("prop_field");
    return slot;
  }

  function widgetSlotRules(wt) {
    switch (wt) {
      case "kpi":
        return { dimSlots: ["sparkline_date"], baseOnlySlots: ["value", "target"] };
      case "bar_chart":
        return { dimSlots: ["category"], baseOnlySlots: ["value"] };
      case "gantt":
        return { dimSlots: [], baseOnlySlots: ["task", "start_date", "end_date", "progress"] };
      case "cartesian":
        return { dimSlots: ["category", "series"], baseOnlySlots: ["value"] };
      case "pie_donut":
      case "waterfall":
      case "funnel":
        return { dimSlots: ["category"], baseOnlySlots: ["value"] };
      case "scatter":
        return { dimSlots: ["color"], baseOnlySlots: ["x", "y", "size"] };
      case "gauge_bullet":
        return { dimSlots: [], baseOnlySlots: ["value"] };
      case "pivot_table":
        return { dimSlots: ["row_dim", "col_dim"], baseOnlySlots: ["value"] };
      case "treemap":
        return { dimSlots: ["category", "sub_category"], baseOnlySlots: ["value"] };
      case "heatmap":
        return { dimSlots: ["x", "y"], baseOnlySlots: ["value"] };
      case "filter_list":
      case "filter_date":
        return { dimSlots: ["field"], baseOnlySlots: [] };
      case "filter_range":
        return { dimSlots: [], baseOnlySlots: ["field"] };
      default:
        return { dimSlots: [], baseOnlySlots: [] };
    }
  }

  function switchWidgetBaseBlock(widgetId, wBlks, wSheetId, newTid) {
    const curW = currentDashboard.widgets.find(function (w) { return w.id === widgetId; });
    if (!curW) return;
    const oldTid = resolveBaseTypeId(curW, wBlks);
    if (oldTid === newTid) return;
    const newBlk = findBlockSchemaIn(wBlks, newTid);
    if (!newBlk) return;

    const wt = curW.widget_type;
    const rules = widgetSlotRules(wt);
    const clearedLabels = [];

    commitDashboardMutation(function (d) {
      const target = d.widgets.find(function (w) { return w.id === widgetId; });
      if (!target) return;
      const nextBindings = [];
      let keptValueSlot = false;

      for (const b of target.bindings || []) {
        if (b.slot === "base_block") continue;
        if (rules.dimSlots.includes(b.slot)) {
          const validBlock = isAncestorOrSelfIn(wBlks, b.type_id, newTid);
          const validField = !b.field_id || Boolean(findFieldInBlocks(wBlks, b.type_id, b.field_id));
          if (validBlock && validField && b.field_id) {
            nextBindings.push(b);
          } else if (b.field_id) {
            clearedLabels.push(slotDisplayLabel(wt, b.slot));
          }
          continue;
        }
        if (rules.baseOnlySlots.includes(b.slot)) {
          if (!b.field_id) {
            // Contagem sem campo específico (ex.: COUNT(*)): migra para o novo bloco sem perda.
            nextBindings.push(Object.assign({}, b, { type_id: newTid }));
            if (b.slot === "value") keptValueSlot = true;
          } else if (b.type_id === newTid && findFieldInBlocks(wBlks, newTid, b.field_id)) {
            nextBindings.push(b);
            if (b.slot === "value") keptValueSlot = true;
          } else {
            clearedLabels.push(slotDisplayLabel(wt, b.slot));
          }
          continue;
        }
        // Slots desconhecidos (extensibilidade D26): preserva apenas se já compatíveis com novo bloco
        if (b.type_id === newTid) {
          nextBindings.push(b);
        } else if (b.field_id) {
          clearedLabels.push(b.slot);
        }
      }

      if ((wt === "kpi" || wt === "gauge_bullet") && !keptValueSlot) {
        nextBindings.unshift(makeBinding("value", newTid, null, [], null, wSheetId));
        if (target.config.agg === "sum" || target.config.agg === "avg") {
          target.config.agg = "count";
        }
      } else if (wt === "pivot_table" && !keptValueSlot) {
        nextBindings.push(makeBinding("value", newTid, null, [], { agg: "count" }, wSheetId));
      } else if (
        (wt === "bar_chart" || wt === "pie_donut" || wt === "treemap" || wt === "heatmap" || wt === "funnel") &&
        !keptValueSlot
      ) {
        if (target.config.agg === "sum" || target.config.agg === "avg") {
          target.config.agg = "count";
        }
      }

      target.bindings = nextBindings;
      ensureBaseBlockBinding(target, newTid, wSheetId);
    });

    const uniqueCleared = Array.from(new Set(clearedLabels));
    if (uniqueCleared.length > 0) {
      const warnText = t("warn_block_switch_cleared", newBlk.name, uniqueCleared.join(", "));
      inspectorBlockWarning = { widgetId, text: warnText };
      showBanner(warnText, "warn");
      renderInspector();
    } else {
      inspectorBlockWarning = null;
      renderInspector();
    }
  }

  function buildDefaultBindingsForSheet(widgetType, blks, sheetId, extraOpts) {
    if (!blks || blks.length === 0) return null;
    if (widgetType === "kpi") {
      const blk = blks.find(function (b) {
        return b.fields.some(function (f) { return f.kind === "number"; });
      }) || blks[0];
      const numField = blk.fields.find(function (f) { return f.kind === "number"; });
      return {
        bindings: [
          makeBinding("value", blk.type_id, numField ? numField.field_id : null, numField ? ["number"] : [], null, sheetId),
        ],
        agg: numField ? "sum" : "count",
        defaultTitle: numField ? t("agg_sum") + " — " + numField.name : t("agg_count") + " — " + blk.name,
      };
    }
    if (widgetType === "bar_chart") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const catField = blk.fields.find(function (f) { return f.kind === "text"; }) || blk.fields[0];
      if (!catField) return null;
      const numField = blk.fields.find(function (f) {
        return f.kind === "number" && f.field_id !== catField.field_id;
      });
      const bindings = [makeBinding("category", blk.type_id, catField.field_id, [], null, sheetId)];
      if (numField) {
        bindings.push(makeBinding("value", blk.type_id, numField.field_id, ["number"], null, sheetId));
      }
      return {
        bindings,
        agg: numField ? "sum" : "count",
        defaultTitle: blk.name + " • " + catField.name,
      };
    }
    if (widgetType === "nested_table") {
      const rootBlk = blks[0];
      const childBlks = blks.filter(function (b) { return b.parent_type_id === rootBlk.type_id; });
      const bindings = [
        makeBinding("root_block", rootBlk.type_id, null, [], null, sheetId),
        makeBinding("table_block", rootBlk.type_id, null, [], { default_expanded: true }, sheetId),
      ];
      for (const f of rootBlk.fields.slice(0, 4)) {
        bindings.push(makeBinding("table_field", rootBlk.type_id, f.field_id, [], null, sheetId));
      }
      if (childBlks.length > 0) {
        bindings.push(makeBinding("table_block", childBlks[0].type_id, null, [], { default_expanded: false }, sheetId));
        for (const f of childBlks[0].fields.slice(0, 4)) {
          bindings.push(makeBinding("table_field", childBlks[0].type_id, f.field_id, [], null, sheetId));
        }
      }
      return {
        bindings,
        defaultTitle: t("default_table") + ": " + rootBlk.name,
      };
    }
    if (widgetType === "gantt") {
      const blk = blks.find(function (b) {
        return b.fields.filter(function (f) { return f.kind === "date" || f.kind === "number"; }).length >= 2;
      }) || blks[0];
      const dateOrNum = blk.fields.filter(function (f) { return f.kind === "date"; });
      const timelineFields =
        dateOrNum.length >= 2
          ? dateOrNum
          : blk.fields.filter(function (f) { return f.kind === "date" || f.kind === "number"; });
      if (timelineFields.length < 2) return null;
      const taskField = blk.fields.find(function (f) { return f.kind === "text"; });
      const progField = blk.fields.find(function (f) {
        return f.kind === "number" &&
          f.field_id !== timelineFields[0].field_id &&
          f.field_id !== timelineFields[1].field_id;
      });
      const bindings = [
        makeBinding("start_date", blk.type_id, timelineFields[0].field_id, ["date", "number"], null, sheetId),
        makeBinding("end_date", blk.type_id, timelineFields[1].field_id, ["date", "number"], null, sheetId),
      ];
      if (taskField) bindings.push(makeBinding("task", blk.type_id, taskField.field_id, [], null, sheetId));
      if (progField) bindings.push(makeBinding("progress", blk.type_id, progField.field_id, ["number"], null, sheetId));
      return {
        bindings,
        defaultTitle: t("default_gantt") + ": " + blk.name,
      };
    }
    if (widgetType === "cartesian") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const preset = extraOpts && extraOpts.preset ? extraOpts.preset : "line";
      const dateField = blk.fields.find(function (f) { return f.kind === "date"; });
      const textField = blk.fields.find(function (f) { return f.kind === "text"; });
      const catField =
        preset === "s_curve" || preset === "line" || preset === "area"
          ? (dateField || textField || blk.fields[0])
          : (textField || dateField || blk.fields[0]);
      if (!catField) return null;
      const numFields = blk.fields.filter(function (f) { return f.kind === "number" && f.field_id !== catField.field_id; });
      const bindings = [makeBinding("category", blk.type_id, catField.field_id, [], null, sheetId)];
      if (numFields.length >= 1) {
        bindings.push(
          makeBinding(
            "value",
            blk.type_id,
            numFields[0].field_id,
            ["number"],
            { agg: "sum", chart_type: preset === "combo" ? "bar" : (preset === "line" || preset === "area" || preset === "s_curve" ? "line" : "bar"), y_axis: 0 },
            sheetId
          )
        );
      }
      if ((preset === "combo" || preset === "s_curve") && numFields.length >= 2) {
        bindings.push(
          makeBinding(
            "value",
            blk.type_id,
            numFields[1].field_id,
            ["number"],
            { agg: "sum", chart_type: "line", y_axis: preset === "combo" ? 1 : 0 },
            sheetId
          )
        );
      }
      return {
        bindings,
        preset,
        dateGranularity: catField.kind === "date" ? "month" : "none",
        defaultTitle: t("w_" + preset) + " — " + blk.name,
      };
    }
    if (widgetType === "filter_list") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const f = blk.fields.find(function (x) { return x.kind === "text"; }) || blk.fields[0];
      if (!f) return null;
      return {
        bindings: [makeBinding("field", blk.type_id, f.field_id, [], null, sheetId)],
        defaultTitle: f.name,
      };
    }
    if (widgetType === "filter_date") {
      const blk = blks.find(function (b) { return b.fields.some(function (f) { return f.kind === "date"; }); });
      if (!blk) return null;
      const f = blk.fields.find(function (x) { return x.kind === "date"; });
      return {
        bindings: [makeBinding("field", blk.type_id, f.field_id, ["date"], null, sheetId)],
        defaultTitle: f.name,
      };
    }
    if (widgetType === "filter_range") {
      const blk = blks.find(function (b) { return b.fields.some(function (f) { return f.kind === "number"; }); });
      if (!blk) return null;
      const f = blk.fields.find(function (x) { return x.kind === "number"; });
      return {
        bindings: [makeBinding("field", blk.type_id, f.field_id, ["number"], null, sheetId)],
        defaultTitle: f.name,
      };
    }
    if (widgetType === "pie_donut") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const cf = blk.fields.find(function (f) { return f.kind === "text"; }) || blk.fields[0];
      if (!cf) return null;
      const vf = blk.fields.find(function (f) { return f.kind === "number" && f.field_id !== cf.field_id; });
      const bindings = [makeBinding("category", blk.type_id, cf.field_id, [], null, sheetId)];
      if (vf) bindings.push(makeBinding("value", blk.type_id, vf.field_id, ["number"], null, sheetId));
      const isDonut = !(extraOpts && extraOpts.innerRadius === 0);
      return {
        bindings,
        agg: vf ? "sum" : "count",
        innerRadius: isDonut ? 50 : 0,
        defaultTitle: t(isDonut ? "w_donut" : "w_pie") + " — " + cf.name,
      };
    }
    if (widgetType === "waterfall") {
      const blk = blks.find(function (b) {
        return b.fields.some(function (f) { return f.kind === "number"; }) && b.fields.length >= 2;
      });
      if (!blk) return null;
      const cf = blk.fields.find(function (f) { return f.kind === "text"; }) || blk.fields[0];
      const vf = blk.fields.find(function (f) { return f.kind === "number" && f.field_id !== cf.field_id; });
      if (!vf) return null;
      return {
        bindings: [
          makeBinding("category", blk.type_id, cf.field_id, [], null, sheetId),
          makeBinding("value", blk.type_id, vf.field_id, ["number"], null, sheetId),
        ],
        defaultTitle: t("w_waterfall") + " — " + vf.name,
      };
    }
    if (widgetType === "scatter") {
      const blk = blks.find(function (b) {
        return b.fields.filter(function (f) { return f.kind === "number"; }).length >= 2;
      });
      if (!blk) return null;
      const nums = blk.fields.filter(function (f) { return f.kind === "number"; });
      const txt = blk.fields.find(function (f) { return f.kind === "text"; });
      const bindings = [
        makeBinding("x", blk.type_id, nums[0].field_id, ["number"], null, sheetId),
        makeBinding("y", blk.type_id, nums[1].field_id, ["number"], null, sheetId),
      ];
      if (nums.length >= 3) bindings.push(makeBinding("size", blk.type_id, nums[2].field_id, ["number"], null, sheetId));
      if (txt) bindings.push(makeBinding("color", blk.type_id, txt.field_id, [], null, sheetId));
      return {
        bindings,
        defaultTitle: t("w_scatter") + " — " + blk.name,
      };
    }
    if (widgetType === "gauge_bullet") {
      const blk = blks.find(function (b) {
        return b.fields.some(function (f) { return f.kind === "number"; });
      }) || blks[0];
      const vf = blk.fields.find(function (f) { return f.kind === "number"; });
      const variant = extraOpts && extraOpts.variant === "gauge" ? "gauge" : "bullet";
      return {
        bindings: [
          makeBinding("value", blk.type_id, vf ? vf.field_id : null, vf ? ["number"] : [], null, sheetId),
          makeBinding("base_block", blk.type_id, null, [], null, sheetId),
        ],
        agg: vf ? "sum" : "count",
        variant,
        defaultTitle: t(variant === "gauge" ? "w_gauge" : "w_bullet") + " — " + (vf ? vf.name : blk.name),
      };
    }
    if (widgetType === "pivot_table") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const textFields = blk.fields.filter(function (f) { return f.kind === "text" || f.kind === "date"; });
      const rd = textFields[0] || blk.fields[0];
      if (!rd) return null;
      const cd = textFields.length >= 2 ? textFields[1] : null;
      const vf = blk.fields.find(function (f) { return f.kind === "number" && f.field_id !== rd.field_id; });
      const bindings = [makeBinding("row_dim", blk.type_id, rd.field_id, [], null, sheetId)];
      if (cd) bindings.push(makeBinding("col_dim", blk.type_id, cd.field_id, [], null, sheetId));
      bindings.push(
        makeBinding("value", blk.type_id, vf ? vf.field_id : null, vf ? ["number"] : [], { agg: vf ? "sum" : "count" }, sheetId)
      );
      return { bindings, defaultTitle: t("w_pivot_table") + " — " + blk.name };
    }
    if (widgetType === "treemap" || widgetType === "funnel") {
      const blk = blks.find(function (b) { return b.fields.length >= 1; }) || blks[0];
      const cf = blk.fields.find(function (f) { return f.kind === "text"; }) || blk.fields[0];
      if (!cf) return null;
      const vf = blk.fields.find(function (f) { return f.kind === "number" && f.field_id !== cf.field_id; });
      const bindings = [makeBinding("category", blk.type_id, cf.field_id, [], null, sheetId)];
      if (vf) bindings.push(makeBinding("value", blk.type_id, vf.field_id, ["number"], null, sheetId));
      return {
        bindings,
        agg: vf ? "sum" : "count",
        defaultTitle: t("w_" + widgetType) + " — " + cf.name,
      };
    }
    if (widgetType === "heatmap") {
      const blk = blks.find(function (b) { return b.fields.length >= 2; });
      if (!blk) return null;
      const dims = blk.fields.filter(function (f) { return f.kind === "text" || f.kind === "date"; });
      const fx = dims[0] || blk.fields[0];
      const fy = dims[1] || blk.fields.find(function (f) { return f.field_id !== fx.field_id; });
      if (!fy) return null;
      const vf = blk.fields.find(function (f) { return f.kind === "number" && f.field_id !== fx.field_id && f.field_id !== fy.field_id; });
      const bindings = [
        makeBinding("x", blk.type_id, fx.field_id, [], null, sheetId),
        makeBinding("y", blk.type_id, fy.field_id, [], null, sheetId),
      ];
      if (vf) bindings.push(makeBinding("value", blk.type_id, vf.field_id, ["number"], null, sheetId));
      return {
        bindings,
        agg: vf ? "sum" : "count",
        defaultTitle: t("w_heatmap") + " — " + blk.name,
      };
    }
    return null;
  }

  /* ===========================
   * Grid Collision & Placement
   * =========================== */

  function rectsOverlap(a, b) {
    return a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
  }

  function clampRect(rect, gridCols) {
    const w = Math.max(1, Math.min(gridCols, Math.round(rect.w)));
    const h = Math.max(1, Math.min(24, Math.round(rect.h)));
    const x = Math.max(0, Math.min(gridCols - w, Math.round(rect.x)));
    const y = Math.max(0, Math.round(rect.y));
    return { x, y, w, h };
  }

  function resolveCollisions(widgets, movedId, gridCols) {
    const list = widgets.map(function (w) {
      return { ref: w, layout: clampRect(w.layout, gridCols) };
    });
    const moved = list.find(function (item) { return item.ref.id === movedId; });
    const placed = [];
    if (moved) placed.push(moved);
    const others = list
      .filter(function (item) { return item !== moved; })
      .sort(function (a, b) { return a.layout.y - b.layout.y || a.layout.x - b.layout.x; });
    for (const item of others) {
      let guard = 0;
      while (
        placed.some(function (p) { return rectsOverlap(item.layout, p.layout); }) &&
        guard < 200
      ) {
        item.layout.y += 1;
        guard += 1;
      }
      placed.push(item);
    }
    for (const item of placed) {
      item.ref.layout = item.layout;
    }
  }

  function findFreeSpot(widgets, w, h, gridCols) {
    for (let y = 0; y < 200; y += 1) {
      for (let x = 0; x <= gridCols - w; x += 1) {
        const cand = { x, y, w, h };
        const collides = widgets.some(function (other) { return rectsOverlap(cand, other.layout); });
        if (!collides) return cand;
      }
    }
    return { x: 0, y: 0, w, h };
  }

  /* ===========================
   * Sync & Undo/Redo
   * =========================== */

  async function pushDashboardToHost(dash) {
    if (!sessionToken || hostClosed) return;
    try {
      const headers = {
        "Content-Type": "application/json",
        "X-Nestor-Token": sessionToken,
      };
      if (activeSheetIdForHistory) {
        headers["X-Nestor-Sheet"] = activeSheetIdForHistory;
      }
      const resp = await fetch("/api/dashboard", {
        method: "POST",
        headers,
        body: JSON.stringify(dash),
        cache: "no-store",
      });
      if (resp.status === 409) {
        return;
      }
      if (!resp.ok) {
        showBanner(t("err_sync_http", resp.status), "error");
      }
    } catch (_) {
      showBanner(t("err_sync_comm"), "error");
    }
  }

  async function pushPalettesToHost(customPalettes) {
    if (!sessionToken || hostClosed) return false;
    try {
      const resp = await fetch("/api/palettes", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Nestor-Token": sessionToken,
        },
        body: JSON.stringify(customPalettes),
        cache: "no-store",
      });
      if (!resp.ok) {
        showBanner(t("err_sync_http", resp.status), "error");
        return false;
      }
      const data = await resp.json();
      if (data && Array.isArray(data.palettes)) {
        paletteLibrary = data.palettes;
      }
      showBanner(t("palette_saved_ok"), "ok");
      setTimeout(hideBanner, 3000);
      return true;
    } catch (_) {
      showBanner(t("err_sync_comm"), "error");
      return false;
    }
  }

  function commitDashboardMutation(mutator) {
    const prev = deepClone(currentDashboard);
    const next = deepClone(currentDashboard);
    next.version = 2;
    mutator(next);
    if (JSON.stringify(prev) === JSON.stringify(next)) return;
    undoStack.push(prev);
    if (undoStack.length > MAX_UNDO) undoStack.shift();
    redoStack = [];
    currentDashboard = next;
    updateUndoButtons();
    renderAll();
    pushDashboardToHost(currentDashboard);
  }

  function performUndo() {
    if (undoStack.length === 0) return;
    redoStack.push(deepClone(currentDashboard));
    currentDashboard = undoStack.pop();
    if (selectedWidgetId && !currentDashboard.widgets.some(function (w) { return w.id === selectedWidgetId; })) {
      selectedWidgetId = null;
    }
    updateUndoButtons();
    renderAll();
    pushDashboardToHost(currentDashboard);
  }

  function performRedo() {
    if (redoStack.length === 0) return;
    undoStack.push(deepClone(currentDashboard));
    currentDashboard = redoStack.pop();
    updateUndoButtons();
    renderAll();
    pushDashboardToHost(currentDashboard);
  }

  /* ===========================
   * Schema Helpers & Declarative Widget Factories
   * =========================== */

  function allBlocks() {
    return currentSchema && Array.isArray(currentSchema.blocks) ? currentSchema.blocks : [];
  }

  function findBlockSchema(typeId) {
    return allBlocks().find(function (b) { return b.type_id === typeId; });
  }

  function descendantBlocksOf(rootTypeId) {
    const blks = allBlocks();
    const out = [];
    const included = new Set([rootTypeId]);
    for (const b of blks) {
      if (b.type_id === rootTypeId || (b.parent_type_id && included.has(b.parent_type_id))) {
        included.add(b.type_id);
        out.push(b);
      }
    }
    return out;
  }

  function addWidget(widgetType, extraOpts) {
    const gridCols = currentDashboard.grid_columns || 12;
    const id = newUuidV4();
    const curPages = Array.isArray(currentDashboard.pages) ? currentDashboard.pages : [];
    const targetPageId =
      curPages.length > 0
        ? (activePageId && curPages.some(function (p) { return p.id === activePageId; }) ? activePageId : curPages[0].id)
        : null;
    const pageWidgets = curPages.length > 0
      ? currentDashboard.widgets.filter(function (w) { return (w.page_id || curPages[0].id) === targetPageId; })
      : currentDashboard.widgets;

    if (
      widgetType === "editorial_title" ||
      widgetType === "editorial_text" ||
      widgetType === "editorial_divider" ||
      widgetType === "editorial_image"
    ) {
      let edWidget = null;
      if (widgetType === "editorial_title") {
        edWidget = {
          id,
          widget_type: "editorial_title",
          title: null,
          page_id: targetPageId,
          layout: findFreeSpot(pageWidgets, 12, 2, gridCols),
          bindings: [],
          config: { text: "{{doc_title}} — {{sheet_name}}", subtitle: "", level: "h1", align: "left" },
        };
      } else if (widgetType === "editorial_text") {
        edWidget = {
          id,
          widget_type: "editorial_text",
          title: t("w_editorial_text"),
          page_id: targetPageId,
          layout: findFreeSpot(pageWidgets, 6, 3, gridCols),
          bindings: [],
          config: { text: "", align: "left" },
        };
      } else if (widgetType === "editorial_divider") {
        edWidget = {
          id,
          widget_type: "editorial_divider",
          title: null,
          page_id: targetPageId,
          layout: findFreeSpot(pageWidgets, 12, 1, gridCols),
          bindings: [],
          config: { label: "" },
        };
      } else {
        edWidget = {
          id,
          widget_type: "editorial_image",
          title: t("w_editorial_image"),
          page_id: targetPageId,
          layout: findFreeSpot(pageWidgets, 4, 3, gridCols),
          bindings: [],
          config: { asset_sha256: "", alt: "", object_fit: "contain" },
        };
      }
      selectedWidgetId = id;
      commitDashboardMutation(function (d) { d.widgets.push(edWidget); });
      return;
    }

    const selectedW = currentDashboard.widgets.find(function (w) { return w.id === selectedWidgetId; });
    const targetSheetId = isMultiSheet
      ? (widgetSourceSheetId(selectedW) || (availableSheets[0] && availableSheets[0].sheet_id) || null)
      : null;
    const blks = isMultiSheet ? blocksForSheet(targetSheetId) : allBlocks();
    if (blks.length === 0) {
      showBanner(t("err_waiting_schema"), "");
      return;
    }
    const built = buildDefaultBindingsForSheet(widgetType, blks, targetSheetId, extraOpts);
    if (!built) {
      if (widgetType === "bar_chart" || widgetType === "cartesian" || widgetType === "filter_list") {
        showBanner(t("err_bar_needs_field"), "");
      } else if (widgetType === "gantt") {
        showBanner(t("err_gantt_needs_fields"), "");
      } else if (widgetType === "filter_date") {
        showBanner(t("err_filter_date_needs_field"), "");
      } else if (widgetType === "filter_range") {
        showBanner(t("err_filter_range_needs_field"), "");
      } else if (widgetType === "scatter") {
        showBanner(t("err_scatter_needs_fields"), "");
      } else {
        showBanner(t("err_bar_needs_field"), "");
      }
      return;
    }
    let widget = null;
    if (widgetType === "pie_donut") {
      widget = {
        id,
        widget_type: "pie_donut",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 5, 4, gridCols),
        bindings: built.bindings,
        config: {
          agg: built.agg || "sum",
          inner_radius: built.innerRadius !== undefined ? built.innerRadius : 50,
          max_slices: 6,
          group_others: true,
          show_legend: true,
          show_values: true,
        },
      };
    } else if (widgetType === "waterfall") {
      widget = {
        id,
        widget_type: "waterfall",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 4, gridCols),
        bindings: built.bindings,
        config: { agg: "sum", show_total: true, show_values: true, max_categories: 20 },
      };
    } else if (widgetType === "scatter") {
      widget = {
        id,
        widget_type: "scatter",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 5, gridCols),
        bindings: built.bindings,
        config: { use_abs_size: false, show_legend: true },
      };
    } else if (widgetType === "pivot_table") {
      widget = {
        id,
        widget_type: "pivot_table",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 8, 5, gridCols),
        bindings: built.bindings,
        config: { max_cols: 40, show_row_totals: true, show_col_totals: true, conditional_rules: [] },
      };
    } else if (widgetType === "treemap") {
      widget = {
        id,
        widget_type: "treemap",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 4, gridCols),
        bindings: built.bindings,
        config: { agg: built.agg || "sum", max_items: 40, group_others: true },
      };
    } else if (widgetType === "heatmap") {
      widget = {
        id,
        widget_type: "heatmap",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 4, gridCols),
        bindings: built.bindings,
        config: { agg: built.agg || "sum", max_x: 30, max_y: 30, scale: "sequential", date_granularity: "month" },
      };
    } else if (widgetType === "funnel") {
      widget = {
        id,
        widget_type: "funnel",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 5, 4, gridCols),
        bindings: built.bindings,
        config: { agg: built.agg || "sum", sort: "value_desc", show_values: true },
      };
    } else if (widgetType === "gauge_bullet") {
      const isG = built.variant === "gauge";
      widget = {
        id,
        widget_type: "gauge_bullet",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 4, isG ? 4 : 2, gridCols),
        bindings: built.bindings,
        config: {
          agg: built.agg || "sum",
          variant: built.variant || "bullet",
          target_value: null,
          min_value: 0,
          max_value: null,
          higher_is_better: true,
        },
      };
    } else if (widgetType === "filter_list" || widgetType === "filter_date" || widgetType === "filter_range") {
      const baseCfg =
        widgetType === "filter_list"
          ? { scope: "page", date_granularity: "none", initial_values: [] }
          : widgetType === "filter_date"
            ? { scope: "page", initial_start: "", initial_end: "" }
            : { scope: "page", initial_min: null, initial_max: null };
      widget = {
        id,
        widget_type: widgetType,
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 4, widgetType === "filter_list" ? 4 : 3, gridCols),
        bindings: built.bindings,
        config: baseCfg,
      };
    } else if (widgetType === "cartesian") {
      widget = {
        id,
        widget_type: "cartesian",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 5, gridCols),
        bindings: built.bindings,
        config: {
          preset: built.preset || "line",
          date_granularity: built.dateGranularity || "none",
          missing_date_policy: "gap",
          show_values: true,
          show_legend: true,
          orientation: "vertical",
          max_categories: 20,
          group_others: true,
          sort: "auto",
          target_line: null,
          s_curve_cutoff_actual: true,
        },
      };
    } else if (widgetType === "kpi") {
      widget = {
        id,
        widget_type: "kpi",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 4, 2, gridCols),
        bindings: built.bindings,
        config: {
          agg: built.agg,
          accent_color: { mode: "role", role: "accent" },
          subtitle: null,
        },
      };
    } else if (widgetType === "bar_chart") {
      widget = {
        id,
        widget_type: "bar_chart",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 6, 5, gridCols),
        bindings: built.bindings,
        config: {
          agg: built.agg,
          orientation: "vertical",
          sort: "value_desc",
          max_bars: 15,
          group_others: true,
          show_values: true,
          color: { mode: "role", role: "series_0" },
        },
      };
    } else if (widgetType === "nested_table") {
      widget = {
        id,
        widget_type: "nested_table",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 12, 6, gridCols),
        bindings: built.bindings,
        config: {
          show_totals: true,
        },
      };
    } else if (widgetType === "gantt") {
      widget = {
        id,
        widget_type: "gantt",
        title: built.defaultTitle,
        layout: findFreeSpot(currentDashboard.widgets, 12, 5, gridCols),
        bindings: built.bindings,
        config: {
          group_by_parent: true,
          done_color: { mode: "role", role: "positive" },
          remaining_color: { mode: "role", role: "neutral" },
          zero_color: { mode: "role", role: "accent" },
        },
      };
    }

    if (!widget) return;
    if (widget.widget_type !== "nested_table" && Array.isArray(widget.bindings) && widget.bindings.length > 0) {
      const initBaseTid = resolveBaseTypeId(widget, blks);
      if (initBaseTid) ensureBaseBlockBinding(widget, initBaseTid, targetSheetId);
    }
    if (targetPageId) widget.page_id = targetPageId;
    selectedWidgetId = id;
    commitDashboardMutation(function (d) {
      d.widgets.push(widget);
      const samePage = targetPageId
        ? d.widgets.filter(function (w) { return (w.page_id || (d.pages && d.pages[0] && d.pages[0].id)) === targetPageId; })
        : d.widgets;
      resolveCollisions(samePage, id, d.grid_columns || 12);
    });
  }

  /* ===========================
   * Drag & Resize (Pointer Events)
   * =========================== */

  function startPointerOp(mode, widgetId, ev, gridEl, cardEl) {
    const widget = currentDashboard.widgets.find(function (w) { return w.id === widgetId; });
    if (!widget) return;
    ev.preventDefault();
    selectedWidgetId = widgetId;

    const gridCols = currentDashboard.grid_columns || 12;
    const gridRect = gridEl.getBoundingClientRect();
    const colStep = (gridRect.width + 12) / gridCols;
    const startX = ev.clientX;
    const startY = ev.clientY;
    const orig = Object.assign({}, widget.layout);
    let previewRect = Object.assign({}, orig);

    cardEl.classList.add("dragging");

    function onMove(moveEv) {
      const dxCols = Math.round((moveEv.clientX - startX) / Math.max(20, colStep));
      const dyRows = Math.round((moveEv.clientY - startY) / ROW_STEP_PX);
      if (mode === "drag") {
        previewRect = clampRect({ x: orig.x + dxCols, y: orig.y + dyRows, w: orig.w, h: orig.h }, gridCols);
      } else {
        previewRect = clampRect(
          { x: orig.x, y: orig.y, w: Math.max(2, orig.w + dxCols), h: Math.max(2, orig.h + dyRows) },
          gridCols
        );
      }
      cardEl.style.gridColumn = (previewRect.x + 1) + " / span " + previewRect.w;
      cardEl.style.gridRow = (previewRect.y + 1) + " / span " + previewRect.h;
    }

    function onUp() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      cardEl.classList.remove("dragging");
      if (
        previewRect.x !== orig.x ||
        previewRect.y !== orig.y ||
        previewRect.w !== orig.w ||
        previewRect.h !== orig.h
      ) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widgetId; });
          if (target) {
            target.layout = previewRect;
            resolveCollisions(d.widgets, widgetId, d.grid_columns || 12);
          }
        });
      } else {
        renderInspector();
      }
    }

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  /* ===========================
   * Properties Inspector & Semantic Color Binding Control
   * =========================== */

  function makePropGroup(labelText, controlEl) {
    const g = document.createElement("div");
    g.className = "prop-group";
    const lbl = document.createElement("label");
    lbl.textContent = labelText;
    g.appendChild(lbl);
    g.appendChild(controlEl);
    return g;
  }

  function makeSelect(options, selectedVal, onChange) {
    const sel = document.createElement("select");
    sel.className = "prop-select";
    for (const opt of options) {
      const o = document.createElement("option");
      o.value = opt.value;
      o.textContent = opt.label;
      if (opt.value === selectedVal) o.selected = true;
      sel.appendChild(o);
    }
    sel.addEventListener("change", function () { onChange(sel.value); });
    return sel;
  }

  function colorRoleOptions() {
    return [
      { value: "accent", label: t("palette_role_accent") },
      { value: "positive", label: t("palette_role_positive") },
      { value: "negative", label: t("palette_role_negative") },
      { value: "neutral", label: t("palette_role_neutral") },
      { value: "series_0", label: t("palette_role_series") + " 1" },
      { value: "series_1", label: t("palette_role_series") + " 2" },
      { value: "series_2", label: t("palette_role_series") + " 3" },
      { value: "series_3", label: t("palette_role_series") + " 4" },
      { value: "series_4", label: t("palette_role_series") + " 5" },
      { value: "series_5", label: t("palette_role_series") + " 6" },
      { value: "series_6", label: t("palette_role_series") + " 7" },
      { value: "series_7", label: t("palette_role_series") + " 8" },
    ];
  }

  function makeColorBindingControl(labelText, currentBinding, defaultRole, onChange) {
    const api = viewerApi();
    const dark = document.documentElement.getAttribute("data-theme") === "dark";
    const variant = api ? api.getActivePaletteVariant(currentDashboard.palette, dark) : defaultPaletteClone().light;
    const isFixed = Boolean(currentBinding && currentBinding.mode === "fixed");
    const activeRole = (currentBinding && currentBinding.mode === "role" && currentBinding.role) || defaultRole;
    const resolvedHex = api
      ? api.resolveColorBinding(currentBinding, defaultRole, variant)
      : variant.accent;

    const box = document.createElement("div");
    box.className = "color-binding-box";

    const modeRow = document.createElement("div");
    modeRow.className = "color-binding-row";
    const swatch = document.createElement("span");
    swatch.className = "color-swatch";
    swatch.style.background = resolvedHex;
    modeRow.appendChild(swatch);

    const modeSel = makeSelect(
      [
        { value: "role", label: t("color_mode_role") },
        { value: "fixed", label: t("color_mode_fixed") },
      ],
      isFixed ? "fixed" : "role",
      function (m) {
        if (m === "fixed") {
          onChange({ mode: "fixed", color: resolvedHex });
        } else {
          onChange({ mode: "role", role: defaultRole });
        }
      }
    );
    modeRow.appendChild(modeSel);
    box.appendChild(modeRow);

    if (isFixed) {
      const pickRow = document.createElement("div");
      pickRow.className = "color-binding-row";
      const inp = document.createElement("input");
      inp.type = "color";
      inp.className = "prop-input";
      inp.value = resolvedHex;
      inp.addEventListener("change", function () {
        onChange({ mode: "fixed", color: inp.value.toUpperCase() });
      });
      const resetBtn = document.createElement("button");
      resetBtn.type = "button";
      resetBtn.className = "editor-btn";
      resetBtn.textContent = t("color_reset_to_role");
      resetBtn.addEventListener("click", function () {
        onChange({ mode: "role", role: defaultRole });
      });
      pickRow.appendChild(inp);
      pickRow.appendChild(resetBtn);
      box.appendChild(pickRow);
    } else {
      const roleSel = makeSelect(colorRoleOptions(), activeRole, function (role) {
        onChange({ mode: "role", role: role });
      });
      box.appendChild(roleSel);
    }

    return makePropGroup(labelText, box);
  }

  function renderInspector() {
    if (!inspectorBody) return;
    inspectorBody.replaceChildren();

    const blks = allBlocks();
    const widget = currentDashboard.widgets.find(function (w) { return w.id === selectedWidgetId; });

    if (!widget) {
      const titleInput = document.createElement("input");
      titleInput.className = "prop-input";
      titleInput.placeholder = (currentContext && currentContext.sheet_name) || t("prop_dashboard_title");
      titleInput.value = currentDashboard.title || "";
      titleInput.addEventListener("change", function () {
        const val = titleInput.value.trim();
        commitDashboardMutation(function (d) { d.title = val ? val : null; });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_dashboard_title"), titleInput));

      // Quick palette selector right in dashboard properties
      const palOpts = allKnownPalettes().map(function (p) {
        return { value: p.id, label: p.name + (p.builtin ? " (" + t("palette_builtin_badge") + ")" : "") };
      });
      const curPalId = (currentDashboard.palette && currentDashboard.palette.id) || "nestor-default";
      inspectorBody.appendChild(
        makePropGroup(
          t("btn_palettes"),
          makeSelect(palOpts, curPalId, function (pid) {
            const found = allKnownPalettes().find(function (p) { return p.id === pid; });
            if (found) {
              commitDashboardMutation(function (d) { d.palette = deepClone(found); });
            }
          })
        )
      );

      const openPalBtn = document.createElement("button");
      openPalBtn.type = "button";
      openPalBtn.className = "editor-btn";
      openPalBtn.textContent = t("palette_modal_title");
      openPalBtn.addEventListener("click", openPaletteModal);
      inspectorBody.appendChild(openPalBtn);

      if (isMultiSheet && availableSheets.length >= 2) {
        const linksBox = document.createElement("div");
        linksBox.className = "prop-group";
        const curLinks = Array.isArray(currentDashboard.sheet_links) ? currentDashboard.sheet_links : [];
        const allFieldChoices = [];
        for (const s of availableSheets) {
          const sBlks = (s.schema && Array.isArray(s.schema.blocks)) ? s.schema.blocks : [];
          for (const b of sBlks) {
            for (const f of b.fields || []) {
              allFieldChoices.push({
                key: s.sheet_id + "::" + b.type_id + "::" + f.field_id,
                sheetId: s.sheet_id,
                typeId: b.type_id,
                fieldId: f.field_id,
                kind: f.kind || "text",
                label: s.sheet_name + " · " + b.name + " · " + f.name + " (" + (f.kind || "text") + ")",
              });
            }
          }
        }
        const labelForKey = function (sid, tid, fid) {
          const m = allFieldChoices.find(function (c) {
            return c.sheetId === sid && c.typeId === tid && c.fieldId === fid;
          });
          return m ? m.label : (sid + " · " + fid);
        };
        if (curLinks.length === 0) {
          const em = document.createElement("div");
          em.style.fontSize = "11.5px";
          em.style.color = "var(--text-muted)";
          em.textContent = t("sheet_links_empty");
          linksBox.appendChild(em);
        } else {
          for (let li = 0; li < curLinks.length; li += 1) {
            const lk = curLinks[li];
            const row = document.createElement("div");
            row.style.display = "flex";
            row.style.gap = "4px";
            row.style.alignItems = "center";
            row.style.marginBottom = "4px";
            const txt = document.createElement("span");
            txt.style.flex = "1";
            txt.style.fontSize = "11px";
            txt.textContent = labelForKey(lk.from_sheet_id, lk.from_type_id, lk.from_field_id) + " ↔ " + labelForKey(lk.to_sheet_id, lk.to_type_id, lk.to_field_id);
            const rm = document.createElement("button");
            rm.type = "button";
            rm.className = "editor-btn";
            rm.textContent = "×";
            rm.title = t("sheet_link_remove");
            rm.addEventListener("click", (function (idToRm) {
              return function () {
                commitDashboardMutation(function (d) {
                  d.sheet_links = (d.sheet_links || []).filter(function (x) { return x.id !== idToRm; });
                });
              };
            })(lk.id));
            row.appendChild(txt);
            row.appendChild(rm);
            linksBox.appendChild(row);
          }
        }
        if (allFieldChoices.length >= 2) {
          const opts = allFieldChoices.map(function (c) { return { value: c.key, label: c.label }; });
          let fromKey = opts[0].value;
          const secondSheetChoice = allFieldChoices.find(function (c) { return c.sheetId !== allFieldChoices[0].sheetId; }) || allFieldChoices[1];
          let toKey = secondSheetChoice.key;
          const fromSel = makeSelect(opts, fromKey, function (v) { fromKey = v; });
          const toSel = makeSelect(opts, toKey, function (v) { toKey = v; });
          linksBox.appendChild(makePropGroup(t("sheet_link_from"), fromSel));
          linksBox.appendChild(makePropGroup(t("sheet_link_to"), toSel));
          const linkErrEl = document.createElement("div");
          linkErrEl.id = "sheet-link-error";
          linkErrEl.className = "preflight-alert danger hidden";
          linkErrEl.style.marginTop = "4px";
          linksBox.appendChild(linkErrEl);
          const addLk = document.createElement("button");
          addLk.type = "button";
          addLk.className = "editor-btn";
          addLk.id = "btn-add-sheet-link";
          addLk.textContent = t("sheet_links_add");
          addLk.addEventListener("click", function () {
            const a = allFieldChoices.find(function (c) { return c.key === fromKey; });
            const b = allFieldChoices.find(function (c) { return c.key === toKey; });
            if (!a || !b || a.sheetId === b.sheetId) return;
            if (a.kind !== b.kind) {
              const msg = t("err_sheet_link_incompatible_kind", a.kind, b.kind);
              linkErrEl.textContent = msg;
              linkErrEl.classList.remove("hidden");
              showBanner(msg, "error");
              return;
            }
            linkErrEl.textContent = "";
            linkErrEl.classList.add("hidden");
            commitDashboardMutation(function (d) {
              if (!Array.isArray(d.sheet_links)) d.sheet_links = [];
              d.sheet_links.push({
                id: "link-" + newUuidV4().slice(0, 8),
                from_sheet_id: a.sheetId,
                from_type_id: a.typeId,
                from_field_id: a.fieldId,
                to_sheet_id: b.sheetId,
                to_type_id: b.typeId,
                to_field_id: b.fieldId,
              });
            });
          });
          linksBox.appendChild(addLk);
        }
        inspectorBody.appendChild(makePropGroup(t("sheet_links_title"), linksBox));
      }

      const p = document.createElement("p");
      p.className = "inspector-empty";
      p.textContent = t("inspector_empty");
      inspectorBody.appendChild(p);
      return;
    }

    const wIssues = currentIssues.filter(function (i) { return i.widget_id === widget.id; });
    if (wIssues.length > 0) {
      const warnBox = document.createElement("div");
      warnBox.className = "preflight-alert";
      warnBox.textContent = t("inspector_degraded_hint");
      inspectorBody.appendChild(warnBox);
    }
    if (inspectorBlockWarning && inspectorBlockWarning.widgetId === widget.id) {
      const blkWarnBox = document.createElement("div");
      blkWarnBox.className = "preflight-alert";
      blkWarnBox.setAttribute("data-block-switch-warning", "true");
      blkWarnBox.textContent = inspectorBlockWarning.text;
      inspectorBody.appendChild(blkWarnBox);
    }

    const titleIn = document.createElement("input");
    titleIn.className = "prop-input";
    titleIn.value = widget.title || "";
    titleIn.placeholder = t("prop_title_placeholder");
    titleIn.addEventListener("change", function () {
      const val = titleIn.value.trim();
      commitDashboardMutation(function (d) {
        const target = d.widgets.find(function (w) { return w.id === widget.id; });
        if (target) target.title = val ? val : null;
      });
    });
    inspectorBody.appendChild(makePropGroup(t("prop_title"), titleIn));

    const cfg = widget.config || {};
    const wt = widget.widget_type;
    const isEditorialWidget =
      wt === "editorial_title" ||
      wt === "editorial_text" ||
      wt === "editorial_divider" ||
      wt === "editorial_image";

    const wSheetId = isMultiSheet ? widgetSourceSheetId(widget) : null;
    const wBlks = isMultiSheet ? blocksForSheet(wSheetId) : blks;
    if (isMultiSheet && !isEditorialWidget && availableSheets.length > 0) {
      const sheetOpts = availableSheets.map(function (s) {
        return { value: s.sheet_id, label: s.sheet_name };
      });
      const sheetSel = makeSelect(sheetOpts, wSheetId || "", function (newSid) {
        const nextBlks = blocksForSheet(newSid);
        if (!nextBlks || nextBlks.length === 0) return;
        const built = buildDefaultBindingsForSheet(widget.widget_type, nextBlks, newSid, {
          preset: cfg.preset,
          variant: cfg.variant,
          innerRadius: cfg.inner_radius,
        });
        if (!built) {
          const fallbackBlk = nextBlks[0];
          const warnText = t("warn_block_switch_cleared", fallbackBlk.name, t("prop_field"));
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (!target) return;
            target.bindings = [];
            ensureBaseBlockBinding(target, fallbackBlk.type_id, newSid);
          });
          inspectorBlockWarning = { widgetId: widget.id, text: warnText };
          showBanner(warnText, "warn");
          renderInspector();
          return;
        }
        inspectorBlockWarning = null;
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          target.bindings = built.bindings;
          if (target.widget_type !== "nested_table") {
            const bTid = resolveBaseTypeId(target, nextBlks);
            if (bTid) ensureBaseBlockBinding(target, bTid, newSid);
          }
          if (built.agg) target.config.agg = built.agg;
        });
      });
      sheetSel.id = "prop-source-sheet";
      inspectorBody.appendChild(makePropGroup(t("prop_source_sheet"), sheetSel));
    }

    const blockOptions = wBlks.map(function (b) {
      const depth = b.depth || 0;
      const prefix = depth > 0 ? "\u00A0\u00A0".repeat(depth) + "↳ " : "";
      return { value: b.type_id, label: prefix + b.name };
    });

    function makeBlockSelect(curTid, onChange) {
      const sel = makeSelect(blockOptions, curTid || "", onChange);
      sel.id = "prop-block";
      sel.setAttribute("data-prop-block", "true");
      return sel;
    }

    function clearBlockWarningIfSame() {
      if (inspectorBlockWarning && inspectorBlockWarning.widgetId === widget.id) {
        inspectorBlockWarning = null;
      }
    }

    const aggOptions = [
      { value: "count", label: t("agg_count") },
      { value: "sum", label: t("agg_sum") },
      { value: "avg", label: t("agg_avg") },
      { value: "min", label: t("agg_min") },
      { value: "max", label: t("agg_max") },
      { value: "distinct", label: t("agg_distinct") },
    ];

    if (wt === "kpi") {
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || "count";

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const b = getBinding(target, "value");
              if (b) {
                b.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
              }
            });
          })
        )
      );

      const fieldOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_all_records")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_field"),
          makeSelect(fieldOpts, (valBind && valBind.field_id) || "", function (newFid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const accepted = target.config.agg === "sum" || target.config.agg === "avg" ? ["number"] : [];
              setSingleBinding(target, "value", makeBinding("value", curTid, newFid || null, newFid ? accepted : [], null, wSheetId));
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      const subIn = document.createElement("input");
      subIn.className = "prop-input";
      subIn.value = cfg.subtitle || "";
      subIn.placeholder = t("prop_subtitle_placeholder");
      subIn.addEventListener("change", function () {
        const val = subIn.value.trim();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.subtitle = val || null;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_subtitle"), subIn));

      inspectorBody.appendChild(
        makeColorBindingControl(t("prop_accent_color"), cfg.accent_color, "accent", function (nextColor) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.accent_color = nextColor;
          });
        })
      );

      // Meta fixa (D33)
      const kpiTargetIn = document.createElement("input");
      kpiTargetIn.type = "number";
      kpiTargetIn.step = "any";
      kpiTargetIn.className = "prop-input";
      kpiTargetIn.value = cfg.target_value !== null && cfg.target_value !== undefined ? String(cfg.target_value) : "";
      kpiTargetIn.addEventListener("change", function () {
        const raw = kpiTargetIn.value.trim();
        const num = raw === "" ? null : Number(raw);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.target_value = num !== null && Number.isFinite(num) ? num : null;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_kpi_target_fixed"), kpiTargetIn));

      // Campo de meta (D33 — medida: somente bloco-base)
      const targetBind = getBinding(widget, "target");
      const numFieldOpts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, "—");
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_kpi_target_field"),
          makeSelect(numFieldOpts, (targetBind && targetBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              setSingleBinding(target, "target", fid ? makeBinding("target", curTid, fid, ["number"], null, wSheetId) : null);
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      // Maior valor é melhor
      const hibLbl = document.createElement("label");
      hibLbl.className = "prop-check";
      const hibChk = document.createElement("input");
      hibChk.type = "checkbox";
      hibChk.checked = cfg.higher_is_better !== false;
      hibChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.higher_is_better = hibChk.checked;
        });
      });
      hibLbl.appendChild(hibChk);
      hibLbl.appendChild(document.createTextNode(t("prop_kpi_higher_better")));
      inspectorBody.appendChild(hibLbl);

      // Minigráfico temporal (D33 — dimensão temporal: bloco-base ou ancestral)
      const sparkBind = getBinding(widget, "sparkline_date");
      const dateFieldOpts = makeDimFieldOptions(wBlks, curTid, function (f) { return f.kind === "date"; }, "—");
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_kpi_sparkline_date"),
          makeSelect(dateFieldOpts, encodeDimValue(sparkBind), function (raw) {
            clearBlockWarningIfSame();
            const parsed = decodeDimValue(raw, curTid);
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              setSingleBinding(
                target,
                "sparkline_date",
                parsed ? makeBinding("sparkline_date", parsed.typeId, parsed.fieldId, ["date"], null, wSheetId) : null
              );
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );
    } else if (wt === "bar_chart") {
      const catBind = getBinding(widget, "category");
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || "count";

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const catOpts = makeDimFieldOptions(wBlks, curTid, null, catBind && catBind.field_id ? null : t("prop_select_field"));
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_category_axis"),
          makeSelect(catOpts, encodeDimValue(catBind), function (raw) {
            clearBlockWarningIfSame();
            const parsed = decodeDimValue(raw, curTid);
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              setSingleBinding(target, "category", parsed ? makeBinding("category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const vb = getBinding(target, "value");
              if (vb) vb.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
            });
          })
        )
      );

      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_record_count")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(valOpts, (valBind && valBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const accepted = target.config.agg === "sum" || target.config.agg === "avg" ? ["number"] : [];
              setSingleBinding(target, "value", fid ? makeBinding("value", curTid, fid, accepted, null, wSheetId) : null);
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      const row = document.createElement("div");
      row.className = "prop-row";
      row.appendChild(
        makePropGroup(
          t("prop_orientation"),
          makeSelect(
            [{ value: "vertical", label: t("prop_vertical") }, { value: "horizontal", label: t("prop_horizontal") }],
            cfg.orientation || "vertical",
            function (ori) {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) target.config.orientation = ori;
              });
            }
          )
        )
      );
      row.appendChild(
        makePropGroup(
          t("prop_sort"),
          makeSelect(
            [
              { value: "value_desc", label: t("prop_sort_val_desc") },
              { value: "value_asc", label: t("prop_sort_val_asc") },
              { value: "label_asc", label: t("prop_sort_lbl_asc") },
              { value: "label_desc", label: t("prop_sort_lbl_desc") },
            ],
            cfg.sort || "value_desc",
            function (srt) {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) target.config.sort = srt;
              });
            }
          )
        )
      );
      inspectorBody.appendChild(row);

      const maxIn = document.createElement("input");
      maxIn.type = "number";
      maxIn.min = "2";
      maxIn.max = "50";
      maxIn.className = "prop-input";
      maxIn.value = String(cfg.max_bars || 20);
      maxIn.addEventListener("change", function () {
        const n = Math.max(2, Math.min(50, parseInt(maxIn.value, 10) || 20));
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.max_bars = n;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_max_bars"), maxIn));

      const grpLbl = document.createElement("label");
      grpLbl.className = "prop-check";
      const grpChk = document.createElement("input");
      grpChk.type = "checkbox";
      grpChk.checked = cfg.group_others !== false;
      grpChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.group_others = grpChk.checked;
        });
      });
      grpLbl.appendChild(grpChk);
      grpLbl.appendChild(document.createTextNode(t("prop_group_others")));
      inspectorBody.appendChild(grpLbl);

      inspectorBody.appendChild(
        makeColorBindingControl(t("prop_bar_color"), cfg.color, "series_0", function (nextColor) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.color = nextColor;
          });
        })
      );
    } else if (wt === "nested_table") {
      const rootBind = getBinding(widget, "root_block");
      const curRootTid = (rootBind && rootBind.type_id) || (wBlks[0] && wBlks[0].type_id);

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_table_root_block"),
          makeBlockSelect(curRootTid, function (newRootTid) {
            if (newRootTid === curRootTid) return;
            const nb = findBlockSchemaIn(wBlks, newRootTid);
            const nextDescIds = new Set(descendantBlocksIn(wBlks, newRootTid).map(function (x) { return x.type_id; }));
            const droppedNames = [];
            for (const tb of getBindings(widget, "table_block")) {
              if (!nextDescIds.has(tb.type_id)) {
                const oldB = findBlockSchemaIn(wBlks, tb.type_id);
                if (oldB) droppedNames.push(oldB.name);
              }
            }
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const nextBinds = [makeBinding("root_block", newRootTid, null, [], null, wSheetId)];
              if (nb) {
                nextBinds.push(makeBinding("table_block", nb.type_id, null, [], { default_expanded: true }, wSheetId));
                for (const f of nb.fields.slice(0, 4)) {
                  nextBinds.push(makeBinding("table_field", nb.type_id, f.field_id, [], null, wSheetId));
                }
              }
              target.bindings = nextBinds;
            });
            if (droppedNames.length > 0 && nb) {
              const warnText = t("warn_block_switch_cleared", nb.name, Array.from(new Set(droppedNames)).join(", "));
              inspectorBlockWarning = { widgetId: widget.id, text: warnText };
              showBanner(warnText, "warn");
              renderInspector();
            } else {
              inspectorBlockWarning = null;
            }
          })
        )
      );

      const totLbl = document.createElement("label");
      totLbl.className = "prop-check";
      const totChk = document.createElement("input");
      totChk.type = "checkbox";
      totChk.checked = Boolean(cfg.show_totals);
      totChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.show_totals = totChk.checked;
        });
      });
      totLbl.appendChild(totChk);
      totLbl.appendChild(document.createTextNode(t("prop_show_totals")));
      inspectorBody.appendChild(totLbl);

      const tableBlocks = getBindings(widget, "table_block");
      const tableFields = getBindings(widget, "table_field");
      const subBlocks = descendantBlocksIn(wBlks, curRootTid);

      for (const b of subBlocks) {
        const hasBlock = tableBlocks.some(function (tb) { return tb.type_id === b.type_id; });
        const box = document.createElement("div");
        box.className = "prop-subbox";

        const bLbl = document.createElement("label");
        bLbl.className = "prop-check";
        const bChk = document.createElement("input");
        bChk.type = "checkbox";
        bChk.checked = hasBlock;
        bChk.disabled = b.type_id === curRootTid;
        bChk.addEventListener("change", function () {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (!target) return;
            if (bChk.checked) {
              target.bindings.push(makeBinding("table_block", b.type_id, null, [], { default_expanded: false }, wSheetId));
              for (const f of b.fields.slice(0, 3)) {
                target.bindings.push(makeBinding("table_field", b.type_id, f.field_id, [], null, wSheetId));
              }
            } else {
              target.bindings = target.bindings.filter(function (x) {
                return !((x.slot === "table_block" || x.slot === "table_field") && x.type_id === b.type_id);
              });
            }
          });
        });
        bLbl.appendChild(bChk);
        const strong = document.createElement("strong");
        strong.textContent = b.name;
        bLbl.appendChild(strong);
        box.appendChild(bLbl);

        if (hasBlock) {
          const selectedFids = tableFields
            .filter(function (tf) { return tf.type_id === b.type_id; })
            .map(function (tf) { return tf.field_id; });
          for (const f of b.fields) {
            const fLbl = document.createElement("label");
            fLbl.className = "prop-check";
            const fChk = document.createElement("input");
            fChk.type = "checkbox";
            fChk.checked = selectedFids.includes(f.field_id);
            fChk.addEventListener("change", function () {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (!target) return;
                if (fChk.checked) {
                  const already = target.bindings.some(function (x) {
                    return x.slot === "table_field" && x.type_id === b.type_id && x.field_id === f.field_id;
                  });
                  if (!already) {
                    target.bindings.push(makeBinding("table_field", b.type_id, f.field_id, [], null, wSheetId));
                  }
                } else {
                  target.bindings = target.bindings.filter(function (x) {
                    return !(x.slot === "table_field" && x.type_id === b.type_id && x.field_id === f.field_id);
                  });
                }
              });
            });
            fLbl.appendChild(fChk);
            fLbl.appendChild(document.createTextNode(f.name + (f.is_calculated ? " (fx)" : "")));
            box.appendChild(fLbl);
          }
        }
        inspectorBody.appendChild(box);
      }
    } else if (wt === "gantt") {
      const startBind = getBinding(widget, "start_date");
      const endBind = getBinding(widget, "end_date");
      const taskBind = getBinding(widget, "task");
      const progBind = getBinding(widget, "progress");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const allFOpts = makeBaseFieldOptions(blk, null, t("prop_none"));
      const tlFOpts = makeBaseFieldOptions(
        blk,
        function (f) { return f.kind === "date" || f.kind === "number"; },
        t("prop_select_field")
      );
      const numFOpts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, t("prop_none"));

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_gantt_task"),
          makeSelect(
            allFOpts,
            (taskBind && taskBind.field_id) || "",
            function (fid) {
              clearBlockWarningIfSame();
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) {
                  setSingleBinding(target, "task", fid ? makeBinding("task", curTid, fid, [], null, wSheetId) : null);
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                }
              });
            }
          )
        )
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_gantt_start"),
          makeSelect(
            tlFOpts,
            (startBind && startBind.field_id) || "",
            function (fid) {
              clearBlockWarningIfSame();
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) {
                  setSingleBinding(target, "start_date", fid ? makeBinding("start_date", curTid, fid, ["date", "number"], null, wSheetId) : null);
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                }
              });
            }
          )
        )
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_gantt_end"),
          makeSelect(
            tlFOpts,
            (endBind && endBind.field_id) || "",
            function (fid) {
              clearBlockWarningIfSame();
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) {
                  setSingleBinding(target, "end_date", fid ? makeBinding("end_date", curTid, fid, ["date", "number"], null, wSheetId) : null);
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                }
              });
            }
          )
        )
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_gantt_progress"),
          makeSelect(
            numFOpts,
            (progBind && progBind.field_id) || "",
            function (fid) {
              clearBlockWarningIfSame();
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) {
                  setSingleBinding(target, "progress", fid ? makeBinding("progress", curTid, fid, ["number"], null, wSheetId) : null);
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                }
              });
            }
          )
        )
      );

      inspectorBody.appendChild(
        makeColorBindingControl(t("prop_gantt_done_color"), cfg.done_color, "positive", function (nextColor) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.done_color = nextColor;
          });
        })
      );
      inspectorBody.appendChild(
        makeColorBindingControl(t("prop_gantt_remaining_color"), cfg.remaining_color, "neutral", function (nextColor) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.remaining_color = nextColor;
          });
        })
      );
      inspectorBody.appendChild(
        makeColorBindingControl(t("prop_gantt_zero_color"), cfg.zero_color, "accent", function (nextColor) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.zero_color = nextColor;
          });
        })
      );
    } else if (wt === "cartesian") {
      const catBind = getBinding(widget, "category");
      const serBind = getBinding(widget, "series");
      const valBinds = getBindings(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curPreset = cfg.preset || "line";

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_preset"),
          makeSelect(
            [
              { value: "line", label: t("w_line") },
              { value: "area", label: t("w_area") },
              { value: "bar_grouped", label: t("w_bar_grouped") },
              { value: "bar_stacked", label: t("w_bar_stacked") },
              { value: "bar_stacked_100", label: t("w_bar_stacked_100") },
              { value: "combo", label: t("w_combo") },
              { value: "pareto", label: t("w_pareto") },
              { value: "s_curve", label: t("w_s_curve") },
            ],
            curPreset,
            function (np) {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) target.config.preset = np;
              });
            }
          )
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const catOpts = makeDimFieldOptions(wBlks, curTid, null, catBind && catBind.field_id ? null : t("prop_select_field"));
      const catFObj = catBind ? findFieldInBlocks(wBlks, catBind.type_id, catBind.field_id) : null;
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_category_axis"),
          makeSelect(
            catOpts,
            encodeDimValue(catBind),
            function (raw) {
              clearBlockWarningIfSame();
              const parsed = decodeDimValue(raw, curTid);
              const fObj = parsed ? findFieldInBlocks(wBlks, parsed.typeId, parsed.fieldId) : null;
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) {
                  setSingleBinding(target, "category", parsed ? makeBinding("category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                  if (fObj && fObj.kind === "date" && (!target.config.date_granularity || target.config.date_granularity === "none")) {
                    target.config.date_granularity = "month";
                  }
                }
              });
            }
          )
        )
      );

      if (catFObj && catFObj.kind === "date") {
        inspectorBody.appendChild(
          makePropGroup(
            t("prop_date_granularity"),
            makeSelect(
              [
                { value: "day", label: t("gran_day") },
                { value: "week", label: t("gran_week") },
                { value: "month", label: t("gran_month") },
                { value: "quarter", label: t("gran_quarter") },
                { value: "year", label: t("gran_year") },
              ],
              cfg.date_granularity || "month",
              function (g) {
                commitDashboardMutation(function (d) {
                  const target = d.widgets.find(function (w) { return w.id === widget.id; });
                  if (target) target.config.date_granularity = g;
                });
              }
            )
          )
        );
      }

      if (curPreset !== "pareto" && curPreset !== "s_curve") {
        const serOpts = makeDimFieldOptions(wBlks, curTid, null, t("prop_none"));
        inspectorBody.appendChild(
          makePropGroup(
            t("prop_series_field"),
            makeSelect(
              serOpts,
              encodeDimValue(serBind),
              function (raw) {
                clearBlockWarningIfSame();
                const parsed = decodeDimValue(raw, curTid);
                commitDashboardMutation(function (d) {
                  const target = d.widgets.find(function (w) { return w.id === widget.id; });
                  if (target) {
                    setSingleBinding(target, "series", parsed ? makeBinding("series", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
                    ensureBaseBlockBinding(target, curTid, wSheetId);
                  }
                });
              }
            )
          )
        );
      }

      const v0 = valBinds[0] || null;
      const v1 = valBinds[1] || null;
      const v0Agg = (v0 && v0.options && v0.options.agg) || cfg.agg || "sum";
      const val1Opts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, t("prop_record_count"));
      const val2Opts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, t("prop_none"));
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(
            val1Opts,
            (v0 && v0.field_id) || "",
            function (fid) {
              clearBlockWarningIfSame();
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (!target) return;
                const rest = target.bindings.filter(function (b) { return b.slot !== "value" && b.slot !== "base_block"; });
                const prevVals = target.bindings.filter(function (b) { return b.slot === "value"; });
                const b0 = makeBinding("value", curTid, fid || null, fid ? ["number"] : [], { agg: fid ? (v0Agg === "count" ? "sum" : v0Agg) : "count", chart_type: curPreset === "combo" ? "bar" : (curPreset === "line" || curPreset === "area" || curPreset === "s_curve" ? "line" : "bar"), y_axis: 0 }, wSheetId);
                rest.push(b0);
                if (prevVals[1]) rest.push(prevVals[1]);
                target.bindings = rest;
                ensureBaseBlockBinding(target, curTid, wSheetId);
              });
            }
          )
        )
      );

      if (curPreset === "combo" || curPreset === "s_curve" || curPreset === "line" || curPreset === "area" || curPreset === "bar_grouped" || curPreset === "bar_stacked") {
        inspectorBody.appendChild(
          makePropGroup(
            t("prop_second_value"),
            makeSelect(
              val2Opts,
              (v1 && v1.field_id) || "",
              function (fid) {
                clearBlockWarningIfSame();
                commitDashboardMutation(function (d) {
                  const target = d.widgets.find(function (w) { return w.id === widget.id; });
                  if (!target) return;
                  const nonVal = target.bindings.filter(function (b) { return b.slot !== "value" && b.slot !== "base_block"; });
                  const prevVals = target.bindings.filter(function (b) { return b.slot === "value"; });
                  if (prevVals[0]) nonVal.push(prevVals[0]);
                  if (fid) {
                    nonVal.push(makeBinding("value", curTid, fid, ["number"], { agg: "sum", chart_type: curPreset === "combo" ? "line" : "bar", y_axis: curPreset === "combo" ? 1 : 0 }, wSheetId));
                  }
                  target.bindings = nonVal;
                  ensureBaseBlockBinding(target, curTid, wSheetId);
                });
              }
            )
          )
        );
      }

      const tgtIn = document.createElement("input");
      tgtIn.type = "number";
      tgtIn.step = "any";
      tgtIn.className = "prop-input";
      tgtIn.placeholder = t("prop_none");
      tgtIn.value = cfg.target_line && cfg.target_line.value !== undefined ? String(cfg.target_line.value) : "";
      tgtIn.addEventListener("change", function () {
        const raw = tgtIn.value.trim();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          if (!raw) {
            target.config.target_line = null;
          } else {
            const num = Number(raw);
            if (Number.isFinite(num)) {
              target.config.target_line = { value: num, label: (target.config.target_line && target.config.target_line.label) || "Meta" };
            }
          }
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_target_value"), tgtIn));

      const legLbl = document.createElement("label");
      legLbl.className = "prop-check";
      const legChk = document.createElement("input");
      legChk.type = "checkbox";
      legChk.checked = cfg.show_legend !== false;
      legChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.show_legend = legChk.checked;
        });
      });
      legLbl.appendChild(legChk);
      legLbl.appendChild(document.createTextNode(t("prop_show_legend")));
      inspectorBody.appendChild(legLbl);

      if (curPreset === "s_curve") {
        const cutLbl = document.createElement("label");
        cutLbl.className = "prop-check";
        const cutChk = document.createElement("input");
        cutChk.type = "checkbox";
        cutChk.checked = cfg.s_curve_cutoff_actual !== false;
        cutChk.addEventListener("change", function () {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.s_curve_cutoff_actual = cutChk.checked;
          });
        });
        cutLbl.appendChild(cutChk);
        cutLbl.appendChild(document.createTextNode(t("prop_scurve_cutoff")));
        inspectorBody.appendChild(cutLbl);
      }
    } else if (wt === "filter_list" || wt === "filter_date" || wt === "filter_range") {
      const fBind = getBinding(widget, "field");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      if (wt === "filter_range") {
        const numOpts = makeBaseFieldOptions(
          blk,
          function (f) { return f.kind === "number"; },
          fBind && fBind.field_id ? null : t("prop_select_field")
        );
        inspectorBody.appendChild(
          makePropGroup(
            t("prop_field"),
            makeSelect(
              numOpts,
              (fBind && fBind.field_id) || "",
              function (fid) {
                clearBlockWarningIfSame();
                commitDashboardMutation(function (d) {
                  const target = d.widgets.find(function (w) { return w.id === widget.id; });
                  if (target) {
                    setSingleBinding(target, "field", fid ? makeBinding("field", curTid, fid, ["number"], null, wSheetId) : null);
                    ensureBaseBlockBinding(target, curTid, wSheetId);
                  }
                });
              }
            )
          )
        );
      } else {
        const fOpts = makeDimFieldOptions(
          wBlks,
          curTid,
          wt === "filter_date" ? function (f) { return f.kind === "date"; } : null,
          fBind && fBind.field_id ? null : t("prop_select_field")
        );
        inspectorBody.appendChild(
          makePropGroup(
            t("prop_field"),
            makeSelect(
              fOpts,
              encodeDimValue(fBind),
              function (raw) {
                clearBlockWarningIfSame();
                const parsed = decodeDimValue(raw, curTid);
                commitDashboardMutation(function (d) {
                  const target = d.widgets.find(function (w) { return w.id === widget.id; });
                  if (target) {
                    const acc = wt === "filter_date" ? ["date"] : [];
                    setSingleBinding(target, "field", parsed ? makeBinding("field", parsed.typeId, parsed.fieldId, acc, null, wSheetId) : null);
                    ensureBaseBlockBinding(target, curTid, wSheetId);
                  }
                });
              }
            )
          )
        );
      }

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_filter_scope"),
          makeSelect(
            [
              { value: "page", label: t("scope_page") },
              { value: "global", label: t("scope_global") },
            ],
            cfg.scope || "page",
            function (sc) {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) target.config.scope = sc;
              });
            }
          )
        )
      );

      const hideParLbl = document.createElement("label");
      hideParLbl.className = "prop-check";
      hideParLbl.title = t("prop_hide_parents_without_matches_tip");
      const hideParChk = document.createElement("input");
      hideParChk.type = "checkbox";
      hideParChk.id = "prop-hide-parents-without-matches";
      hideParChk.checked = Boolean(cfg.hide_parents_without_matches);
      hideParChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) {
            if (!target.config || typeof target.config !== "object") target.config = {};
            target.config.hide_parents_without_matches = hideParChk.checked;
          }
        });
      });
      hideParLbl.appendChild(hideParChk);
      hideParLbl.appendChild(document.createTextNode(t("prop_hide_parents_without_matches")));
      inspectorBody.appendChild(hideParLbl);
    } else if (wt === "pie_donut") {
      const catBind = getBinding(widget, "category");
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || (valBind && valBind.field_id ? "sum" : "count");

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const catOpts = makeDimFieldOptions(wBlks, curTid, null, catBind && catBind.field_id ? null : t("prop_select_field"));
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_category_axis"),
          makeSelect(catOpts, encodeDimValue(catBind), function (raw) {
            clearBlockWarningIfSame();
            const parsed = decodeDimValue(raw, curTid);
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              setSingleBinding(target, "category", parsed ? makeBinding("category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const vb = getBinding(target, "value");
              if (vb) vb.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
            });
          })
        )
      );

      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_record_count")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(valOpts, (valBind && valBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              if (!fid) {
                setSingleBinding(target, "value", null);
                target.config.agg = "count";
              } else {
                const nextAgg = target.config.agg === "count" ? "sum" : target.config.agg;
                target.config.agg = nextAgg;
                const acc = nextAgg === "sum" || nextAgg === "avg" ? ["number"] : [];
                setSingleBinding(target, "value", makeBinding("value", curTid, fid, acc, null, wSheetId));
              }
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );
      const irIn = document.createElement("input");
      irIn.type = "number";
      irIn.min = "0";
      irIn.max = "75";
      irIn.className = "prop-input";
      irIn.value = String(cfg.inner_radius !== undefined ? cfg.inner_radius : 50);
      irIn.addEventListener("change", function () {
        const n = parseInt(irIn.value, 10);
        if (Number.isFinite(n)) {
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.inner_radius = Math.max(0, Math.min(75, n));
          });
        }
      });
      inspectorBody.appendChild(makePropGroup(t("prop_inner_radius"), irIn));
    } else if (wt === "waterfall") {
      const catBind = getBinding(widget, "category");
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || "sum";

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const catOpts = makeDimFieldOptions(wBlks, curTid, null, catBind && catBind.field_id ? null : t("prop_select_field"));
      const numOpts = makeBaseFieldOptions(
        blk,
        function (f) { return f.kind === "number"; },
        valBind && valBind.field_id ? null : t("prop_select_field")
      );
      inspectorBody.appendChild(
        makePropGroup(t("prop_category_axis"), makeSelect(catOpts, encodeDimValue(catBind), function (raw) {
          clearBlockWarningIfSame();
          const parsed = decodeDimValue(raw, curTid);
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (!target) return;
            setSingleBinding(target, "category", parsed ? makeBinding("category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
            ensureBaseBlockBinding(target, curTid, wSheetId);
          });
        }))
      );
      inspectorBody.appendChild(
        makePropGroup(t("prop_aggregation"), makeSelect(aggOptions, curAgg, function (newAgg) {
          clearBlockWarningIfSame();
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.agg = newAgg;
          });
        }))
      );
      inspectorBody.appendChild(
        makePropGroup(t("prop_value"), makeSelect(numOpts, (valBind && valBind.field_id) || "", function (fid) {
          clearBlockWarningIfSame();
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (!target) return;
            setSingleBinding(target, "value", fid ? makeBinding("value", curTid, fid, ["number"], null, wSheetId) : null);
            ensureBaseBlockBinding(target, curTid, wSheetId);
          });
        }))
      );
      const totLbl = document.createElement("label");
      totLbl.className = "prop-check";
      const totChk = document.createElement("input");
      totChk.type = "checkbox";
      totChk.checked = cfg.show_total !== false;
      totChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.show_total = totChk.checked;
        });
      });
      totLbl.appendChild(totChk);
      totLbl.appendChild(document.createTextNode(t("prop_show_total_bar")));
      inspectorBody.appendChild(totLbl);

      const subIn = document.createElement("input");
      subIn.className = "prop-input";
      subIn.id = "prop-waterfall-subtotals";
      subIn.placeholder = t("prop_waterfall_subtotals_placeholder");
      subIn.value = Array.isArray(cfg.subtotal_categories)
        ? cfg.subtotal_categories.join(", ")
        : (cfg.subtotal_categories || "");
      subIn.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.subtotal_categories = subIn.value.trim();
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_waterfall_subtotals"), subIn));
    } else if (wt === "scatter") {
      const xBind = getBinding(widget, "x");
      const yBind = getBinding(widget, "y");
      const sBind = getBinding(widget, "size");
      const cBind = getBinding(widget, "color");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const xNumOpts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, xBind && xBind.field_id ? null : t("prop_select_field"));
      const yNumOpts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, yBind && yBind.field_id ? null : t("prop_select_field"));
      const optNumOpts = makeBaseFieldOptions(blk, function (f) { return f.kind === "number"; }, "—");
      const optColorOpts = makeDimFieldOptions(wBlks, curTid, null, "—");
      inspectorBody.appendChild(makePropGroup(t("prop_x_field"), makeSelect(xNumOpts, (xBind && xBind.field_id) || "", function (fid) {
        clearBlockWarningIfSame();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "x", fid ? makeBinding("x", curTid, fid, ["number"], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_y_field"), makeSelect(yNumOpts, (yBind && yBind.field_id) || "", function (fid) {
        clearBlockWarningIfSame();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "y", fid ? makeBinding("y", curTid, fid, ["number"], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_size_field"), makeSelect(optNumOpts, (sBind && sBind.field_id) || "", function (fid) {
        clearBlockWarningIfSame();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "size", fid ? makeBinding("size", curTid, fid, ["number"], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_color_field"), makeSelect(optColorOpts, encodeDimValue(cBind), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "color", parsed ? makeBinding("color", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      const absLbl = document.createElement("label");
      absLbl.className = "prop-check";
      const absChk = document.createElement("input");
      absChk.type = "checkbox";
      absChk.checked = Boolean(cfg.use_abs_size);
      absChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.use_abs_size = absChk.checked;
        });
      });
      absLbl.appendChild(absChk);
      absLbl.appendChild(document.createTextNode(t("prop_use_abs_size")));
      inspectorBody.appendChild(absLbl);
    } else if (wt === "gauge_bullet") {
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || (valBind && valBind.field_id ? "sum" : "count");

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_gauge_variant"),
          makeSelect(
            [
              { value: "bullet", label: t("variant_bullet") },
              { value: "gauge", label: t("variant_gauge") },
            ],
            cfg.variant || "bullet",
            function (v) {
              commitDashboardMutation(function (d) {
                const target = d.widgets.find(function (w) { return w.id === widget.id; });
                if (target) target.config.variant = v;
              });
            }
          )
        )
      );

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const b = getBinding(target, "value");
              if (b) b.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
            });
          })
        )
      );

      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_all_records")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_field"),
          makeSelect(valOpts, (valBind && valBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const nextAgg = fid ? (target.config.agg === "count" ? "sum" : target.config.agg) : "count";
              target.config.agg = nextAgg;
              const acc = fid && (nextAgg === "sum" || nextAgg === "avg") ? ["number"] : [];
              setSingleBinding(target, "value", makeBinding("value", curTid, fid || null, acc, null, wSheetId));
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      const tIn = document.createElement("input");
      tIn.type = "number";
      tIn.step = "any";
      tIn.className = "prop-input";
      tIn.value = cfg.target_value !== null && cfg.target_value !== undefined ? String(cfg.target_value) : "";
      tIn.addEventListener("change", function () {
        const raw = tIn.value.trim();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.target_value = raw === "" ? null : Number(raw);
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_kpi_target_fixed"), tIn));
      const mxIn = document.createElement("input");
      mxIn.type = "number";
      mxIn.step = "any";
      mxIn.className = "prop-input";
      mxIn.value = cfg.max_value !== null && cfg.max_value !== undefined ? String(cfg.max_value) : "";
      mxIn.addEventListener("change", function () {
        const raw = mxIn.value.trim();
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.max_value = raw === "" ? null : Number(raw);
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_max_scale"), mxIn));
    } else if (wt === "pivot_table") {
      const rBinds = getBindings(widget, "row_dim");
      const cBind = getBinding(widget, "col_dim");
      const vBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curValAgg = (vBind && vBind.options && vBind.options.agg) || (vBind && vBind.field_id ? "sum" : "count");

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const dimOpts = makeDimFieldOptions(wBlks, curTid, null, "—");
      inspectorBody.appendChild(makePropGroup(t("prop_row_dim"), makeSelect(dimOpts, encodeDimValue(rBinds[0]), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          const curRows = target.bindings.filter(function (b) { return b.slot === "row_dim"; });
          const others = target.bindings.filter(function (b) { return b.slot !== "row_dim" && b.slot !== "base_block"; });
          const nextRows = [];
          if (parsed) nextRows.push(makeBinding("row_dim", parsed.typeId, parsed.fieldId, [], null, wSheetId));
          if (curRows[1] && (!parsed || curRows[1].type_id !== parsed.typeId || curRows[1].field_id !== parsed.fieldId)) {
            nextRows.push(curRows[1]);
          }
          target.bindings = nextRows.concat(others);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_row_dim2"), makeSelect(dimOpts, encodeDimValue(rBinds[1]), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          const curRows = target.bindings.filter(function (b) { return b.slot === "row_dim"; });
          const others = target.bindings.filter(function (b) { return b.slot !== "row_dim" && b.slot !== "base_block"; });
          const first = curRows[0] ? [curRows[0]] : [];
          if (parsed) first.push(makeBinding("row_dim", parsed.typeId, parsed.fieldId, [], null, wSheetId));
          target.bindings = first.concat(others);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_col_dim"), makeSelect(dimOpts, encodeDimValue(cBind), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "col_dim", parsed ? makeBinding("col_dim", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curValAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const vb = getBinding(target, "value");
              const fid = vb ? vb.field_id : null;
              const acc = fid && (newAgg === "sum" || newAgg === "avg") ? ["number"] : [];
              setSingleBinding(target, "value", makeBinding("value", curTid, fid || null, acc, { agg: newAgg }, wSheetId));
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );

      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curValAgg === "sum" || curValAgg === "avg" ? f.kind === "number" : true; },
        t("prop_record_count")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(valOpts, (vBind && vBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              const nextAgg = fid ? (curValAgg === "count" ? "sum" : curValAgg) : "count";
              const acc = fid && (nextAgg === "sum" || nextAgg === "avg") ? ["number"] : [];
              setSingleBinding(target, "value", makeBinding("value", curTid, fid || null, acc, { agg: nextAgg }, wSheetId));
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );
    } else if (wt === "treemap" || wt === "funnel") {
      const catBind = getBinding(widget, "category");
      const subBind = getBinding(widget, "sub_category");
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || (valBind && valBind.field_id ? "sum" : "count");

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const catOpts = makeDimFieldOptions(wBlks, curTid, null, catBind && catBind.field_id ? null : t("prop_select_field"));
      inspectorBody.appendChild(makePropGroup(t("prop_category_axis"), makeSelect(catOpts, encodeDimValue(catBind), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "category", parsed ? makeBinding("category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      if (wt === "treemap") {
        const subOpts = makeDimFieldOptions(wBlks, curTid, null, "—");
        inspectorBody.appendChild(makePropGroup(t("prop_sub_category"), makeSelect(subOpts, encodeDimValue(subBind), function (raw) {
          clearBlockWarningIfSame();
          const parsed = decodeDimValue(raw, curTid);
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (!target) return;
            setSingleBinding(target, "sub_category", parsed ? makeBinding("sub_category", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
            ensureBaseBlockBinding(target, curTid, wSheetId);
          });
        })));
      }
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const vb = getBinding(target, "value");
              if (vb) vb.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
            });
          })
        )
      );
      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_record_count")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(valOpts, (valBind && valBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              if (!fid) {
                setSingleBinding(target, "value", null);
                target.config.agg = "count";
              } else {
                const nextAgg = target.config.agg === "count" ? "sum" : target.config.agg;
                target.config.agg = nextAgg;
                const acc = nextAgg === "sum" || nextAgg === "avg" ? ["number"] : [];
                setSingleBinding(target, "value", makeBinding("value", curTid, fid, acc, null, wSheetId));
              }
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );
      if (wt === "funnel") {
        const msIn = document.createElement("input");
        msIn.type = "number";
        msIn.className = "prop-input";
        msIn.id = "prop-funnel-max-stages";
        msIn.min = "1";
        msIn.max = "50";
        msIn.value = String(cfg.max_stages || 8);
        msIn.addEventListener("change", function () {
          const v = Math.max(1, Math.min(50, parseInt(msIn.value, 10) || 8));
          commitDashboardMutation(function (d) {
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.max_stages = v;
          });
        });
        inspectorBody.appendChild(makePropGroup(t("prop_max_stages"), msIn));
      }
    } else if (wt === "heatmap") {
      const xBind = getBinding(widget, "x");
      const yBind = getBinding(widget, "y");
      const valBind = getBinding(widget, "value");
      const curTid = resolveBaseTypeId(widget, wBlks);
      const blk = findBlockSchemaIn(wBlks, curTid) || wBlks[0];
      const curAgg = cfg.agg || (valBind && valBind.field_id ? "sum" : "count");

      inspectorBody.appendChild(
        makePropGroup(
          t("prop_block"),
          makeBlockSelect(curTid, function (newTid) {
            switchWidgetBaseBlock(widget.id, wBlks, wSheetId, newTid);
          })
        )
      );

      const xOpts = makeDimFieldOptions(wBlks, curTid, null, xBind && xBind.field_id ? null : t("prop_select_field"));
      const yOpts = makeDimFieldOptions(wBlks, curTid, null, yBind && yBind.field_id ? null : t("prop_select_field"));
      inspectorBody.appendChild(makePropGroup(t("prop_heatmap_x"), makeSelect(xOpts, encodeDimValue(xBind), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "x", parsed ? makeBinding("x", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_heatmap_y"), makeSelect(yOpts, encodeDimValue(yBind), function (raw) {
        clearBlockWarningIfSame();
        const parsed = decodeDimValue(raw, curTid);
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          setSingleBinding(target, "y", parsed ? makeBinding("y", parsed.typeId, parsed.fieldId, [], null, wSheetId) : null);
          ensureBaseBlockBinding(target, curTid, wSheetId);
        });
      })));
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_aggregation"),
          makeSelect(aggOptions, curAgg, function (newAgg) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              target.config.agg = newAgg;
              const vb = getBinding(target, "value");
              if (vb) vb.accepted_kinds = newAgg === "sum" || newAgg === "avg" ? ["Number"] : [];
            });
          })
        )
      );
      const valOpts = makeBaseFieldOptions(
        blk,
        function (f) { return curAgg === "sum" || curAgg === "avg" ? f.kind === "number" : true; },
        t("prop_record_count")
      );
      inspectorBody.appendChild(
        makePropGroup(
          t("prop_value"),
          makeSelect(valOpts, (valBind && valBind.field_id) || "", function (fid) {
            clearBlockWarningIfSame();
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (!target) return;
              if (!fid) {
                setSingleBinding(target, "value", null);
                target.config.agg = "count";
              } else {
                const nextAgg = target.config.agg === "count" ? "sum" : target.config.agg;
                target.config.agg = nextAgg;
                const acc = nextAgg === "sum" || nextAgg === "avg" ? ["number"] : [];
                setSingleBinding(target, "value", makeBinding("value", curTid, fid, acc, null, wSheetId));
              }
              ensureBaseBlockBinding(target, curTid, wSheetId);
            });
          })
        )
      );
      inspectorBody.appendChild(makePropGroup(t("prop_heatmap_scale"), makeSelect([
        { value: "sequential", label: t("scale_sequential") },
        { value: "diverging", label: t("scale_diverging") },
      ], cfg.scale || "sequential", function (sc) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.scale = sc;
        });
      })));
    } else if (wt === "editorial_title") {
      const txtIn = document.createElement("input");
      txtIn.className = "prop-input";
      txtIn.value = cfg.text || "";
      txtIn.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.text = txtIn.value;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_text"), txtIn));
      const subIn = document.createElement("input");
      subIn.className = "prop-input";
      subIn.value = cfg.subtitle || "";
      subIn.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.subtitle = subIn.value;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_subtitle"), subIn));
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_heading"), makeSelect([
        { value: "h1", label: "H1" },
        { value: "h2", label: "H2" },
        { value: "h3", label: "H3" },
      ], cfg.level || "h1", function (lv) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.level = lv;
        });
      })));
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_align"), makeSelect([
        { value: "left", label: "Left" },
        { value: "center", label: "Center" },
        { value: "right", label: "Right" },
      ], cfg.align || "left", function (al) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.align = al;
        });
      })));
    } else if (wt === "editorial_text") {
      const ta = document.createElement("textarea");
      ta.className = "prop-input";
      ta.rows = 5;
      ta.value = cfg.text || "";
      ta.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.text = ta.value;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_text"), ta));
    } else if (wt === "editorial_divider") {
      const dlIn = document.createElement("input");
      dlIn.className = "prop-input";
      dlIn.value = cfg.label || "";
      dlIn.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.label = dlIn.value;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_divider_label"), dlIn));
    } else if (wt === "editorial_image") {
      const imgFile = document.createElement("input");
      imgFile.type = "file";
      imgFile.id = "prop-editorial-image-file";
      imgFile.accept = "image/png,image/jpeg,image/webp";
      imgFile.className = "prop-input";
      imgFile.addEventListener("change", async function () {
        const f = imgFile.files && imgFile.files[0];
        if (!f || !sessionToken) return;
        try {
          const ab = await f.arrayBuffer();
          const resp = await fetch("/api/assets/image", {
            method: "POST",
            headers: { "X-Nestor-Token": sessionToken, "Content-Type": "application/octet-stream" },
            body: ab,
            cache: "no-store",
          });
          if (!resp.ok) {
            showBanner(t("err_image_upload"), "error");
            return;
          }
          const asset = await resp.json();
          const existing = Array.isArray(currentDashboard.assets) ? currentDashboard.assets : [];
          const already = existing.some(function (a) { return a.sha256 === asset.sha256; });
          const curBytes = existing.reduce(function (acc, a) { return acc + (a.size_bytes || 0); }, 0);
          if (!already && curBytes + (asset.size_bytes || 0) > 2 * 1024 * 1024) {
            showBanner(t("err_assets_quota"), "error");
            return;
          }
          commitDashboardMutation(function (d) {
            if (!Array.isArray(d.assets)) d.assets = [];
            if (!d.assets.some(function (a) { return a.sha256 === asset.sha256; })) {
              d.assets.push(asset);
            }
            const target = d.widgets.find(function (w) { return w.id === widget.id; });
            if (target) target.config.asset_sha256 = asset.sha256;
          });
        } catch (_) {
          showBanner(t("err_image_upload"), "error");
        }
      });
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_image_upload"), imgFile));
      const altIn = document.createElement("input");
      altIn.className = "prop-input";
      altIn.value = cfg.alt || "";
      altIn.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.alt = altIn.value;
        });
      });
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_image_alt"), altIn));
      inspectorBody.appendChild(makePropGroup(t("prop_editorial_image_fit"), makeSelect([
        { value: "contain", label: "Contain" },
        { value: "cover", label: "Cover" },
      ], cfg.object_fit || "contain", function (fit) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) target.config.object_fit = fit;
        });
      })));
    }

    // Formatação condicional (D39) para KPI, Barras, Tabela Dinâmica
    if (wt === "kpi" || wt === "bar_chart" || wt === "pivot_table" || wt === "nested_table") {
      const rulesBox = document.createElement("div");
      rulesBox.className = "prop-group";
      const curRules = Array.isArray(cfg.conditional_rules) ? cfg.conditional_rules : [];
      for (let ri = 0; ri < curRules.length; ri += 1) {
        const r = curRules[ri];
        const rowDiv = document.createElement("div");
        rowDiv.style.display = "flex";
        rowDiv.style.gap = "4px";
        rowDiv.style.marginBottom = "4px";
        const summary = document.createElement("span");
        summary.style.flex = "1";
        summary.style.fontSize = "11.5px";
        summary.textContent = r.kind === "threshold"
          ? (r.op + " " + r.value + " → " + (r.color_role || "positive"))
          : r.kind === "color_scale"
            ? t("cond_kind_scale")
            : t("cond_kind_bar");
        const rmBtn = document.createElement("button");
        rmBtn.type = "button";
        rmBtn.className = "editor-btn";
        rmBtn.textContent = "×";
        rmBtn.title = t("cond_remove");
        rmBtn.addEventListener("click", (function (idx) {
          return function () {
            commitDashboardMutation(function (d) {
              const target = d.widgets.find(function (w) { return w.id === widget.id; });
              if (target && Array.isArray(target.config.conditional_rules)) {
                target.config.conditional_rules.splice(idx, 1);
              }
            });
          };
        })(ri));
        rowDiv.appendChild(summary);
        rowDiv.appendChild(rmBtn);
        rulesBox.appendChild(rowDiv);
      }
      const addRow = document.createElement("div");
      addRow.style.display = "flex";
      addRow.style.gap = "4px";
      const defaultKind = wt === "pivot_table" ? "data_bar" : "threshold";
      let newRuleKind = defaultKind;
      const kindOpts = wt === "kpi" || wt === "bar_chart"
        ? [
            { value: "threshold", label: t("cond_kind_threshold") },
            { value: "color_scale", label: t("cond_kind_scale") },
          ]
        : [
            { value: "threshold", label: t("cond_kind_threshold") },
            { value: "color_scale", label: t("cond_kind_scale") },
            { value: "data_bar", label: t("cond_kind_bar") },
          ];
      const kindSel = makeSelect(kindOpts, defaultKind, function (v) { newRuleKind = v; });
      kindSel.style.flex = "1";
      const addRuleBtn = document.createElement("button");
      addRuleBtn.type = "button";
      addRuleBtn.className = "editor-btn";
      addRuleBtn.textContent = t("cond_add_rule");
      addRuleBtn.addEventListener("click", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (!target) return;
          if (!Array.isArray(target.config.conditional_rules)) target.config.conditional_rules = [];
          if (newRuleKind === "data_bar") {
            target.config.conditional_rules.push({ kind: "data_bar", color_role: "accent" });
          } else if (newRuleKind === "color_scale") {
            target.config.conditional_rules.push({ kind: "color_scale", scale: "sequential" });
          } else {
            target.config.conditional_rules.push({ kind: "threshold", op: "gte", value: 0, color_role: "positive" });
          }
        });
      });
      addRow.appendChild(kindSel);
      addRow.appendChild(addRuleBtn);
      rulesBox.appendChild(addRow);
      inspectorBody.appendChild(makePropGroup(t("prop_cond_rules"), rulesBox));
    }

    const isFilterWidget =
      wt === "filter_list" ||
      wt === "filter_date" ||
      wt === "filter_range" ||
      wt === "editorial_title" ||
      wt === "editorial_text" ||
      wt === "editorial_divider" ||
      wt === "editorial_image";
    if (!isFilterWidget) {
      const cfOpts = [
        { value: "both", label: t("cf_both") },
        { value: "source_only", label: t("cf_source_only") },
        { value: "target_only", label: t("cf_target_only") },
        { value: "none", label: t("cf_none") },
      ];
      const cfSel = makeSelect(cfOpts, cfg.cross_filter_role || "both", function (role) {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) {
            if (!target.config || typeof target.config !== "object") target.config = {};
            target.config.cross_filter_role = role;
          }
        });
      });
      cfSel.id = "prop-cross-filter-role";
      inspectorBody.appendChild(makePropGroup(t("prop_cross_filter_role"), cfSel));

      const fbcLbl = document.createElement("label");
      fbcLbl.className = "prop-check";
      fbcLbl.title = t("prop_filter_by_selected_children_tip");
      const fbcChk = document.createElement("input");
      fbcChk.type = "checkbox";
      fbcChk.id = "prop-filter-by-children";
      fbcChk.checked = Boolean(cfg.filter_by_selected_children);
      fbcChk.addEventListener("change", function () {
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) {
            if (!target.config || typeof target.config !== "object") target.config = {};
            target.config.filter_by_selected_children = fbcChk.checked;
          }
        });
      });
      fbcLbl.appendChild(fbcChk);
      fbcLbl.appendChild(document.createTextNode(t("prop_filter_by_selected_children")));
      inspectorBody.appendChild(fbcLbl);
    }

    const divider = document.createElement("div");
    divider.className = "prop-divider";
    inspectorBody.appendChild(divider);

    const gridCols = currentDashboard.grid_columns || 12;
    const geomRow = document.createElement("div");
    geomRow.className = "prop-row-4";
    for (const [key, lblKey] of [["x", "prop_col"], ["y", "prop_row"], ["w", "prop_width"], ["h", "prop_height"]]) {
      const inp = document.createElement("input");
      inp.type = "number";
      inp.className = "prop-input";
      inp.min = key === "w" || key === "h" ? "1" : "0";
      inp.max = key === "x" || key === "w" ? String(gridCols) : "200";
      inp.value = String(widget.layout[key]);
      inp.addEventListener("change", function () {
        const val = parseInt(inp.value, 10);
        if (!Number.isFinite(val)) return;
        commitDashboardMutation(function (d) {
          const target = d.widgets.find(function (w) { return w.id === widget.id; });
          if (target) {
            target.layout[key] = val;
            resolveCollisions(d.widgets, widget.id, d.grid_columns || 12);
          }
        });
      });
      geomRow.appendChild(makePropGroup(t(lblKey), inp));
    }
    inspectorBody.appendChild(geomRow);

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "editor-btn danger";
    delBtn.textContent = t("btn_delete_widget");
    delBtn.addEventListener("click", function () {
      const idToDel = widget.id;
      selectedWidgetId = null;
      commitDashboardMutation(function (d) {
        d.widgets = d.widgets.filter(function (w) { return w.id !== idToDel; });
      });
    });
    inspectorBody.appendChild(delBtn);
  }

  /* ===========================
   * Palette Configuration Screen (D28A)
   * =========================== */

  function allKnownPalettes() {
    const out = paletteLibrary.slice();
    if (
      currentDashboard.palette &&
      currentDashboard.palette.id &&
      !out.some(function (p) { return p.id === currentDashboard.palette.id; })
    ) {
      out.push(deepClone(currentDashboard.palette));
    }
    return out;
  }

  function openPaletteModal() {
    if (!paletteModal) return;
    const all = allKnownPalettes();
    const curId = (currentDashboard.palette && currentDashboard.palette.id) || (all[0] && all[0].id);
    paletteSelectedId = curId;
    const found = all.find(function (p) { return p.id === curId; }) || all[0] || defaultPaletteClone();
    paletteDraft = deepClone(found);
    paletteEditVariant = document.documentElement.getAttribute("data-theme") === "dark" ? "dark" : "light";
    renderPaletteModal();
    paletteModal.classList.remove("hidden");
  }

  function closePaletteModal() {
    if (paletteModal) paletteModal.classList.add("hidden");
  }

  function renderPalettePreview(variant) {
    const box = document.createElement("div");
    box.className = "palette-preview-card";
    box.style.background = variant.background;
    box.style.color = variant.text;

    const surface = document.createElement("div");
    surface.className = "palette-preview-surface";
    surface.style.background = variant.surface;
    surface.style.color = variant.text;
    surface.style.borderLeft = "4px solid " + variant.accent;

    const head = document.createElement("div");
    head.style.display = "flex";
    head.style.justifyContent = "space-between";
    head.style.alignItems = "center";
    const strong = document.createElement("strong");
    strong.textContent = paletteDraft.name || t("palette_preview_title");
    const metric = document.createElement("span");
    metric.style.fontWeight = "700";
    metric.style.color = variant.accent;
    metric.textContent = "R$ 128.450";
    head.appendChild(strong);
    head.appendChild(metric);
    surface.appendChild(head);

    const bars = document.createElement("div");
    bars.className = "palette-preview-bars";
    const heights = [82, 64, 94, 48, 72, 58, 40, 68];
    const series = Array.isArray(variant.series) ? variant.series : [variant.accent];
    for (let i = 0; i < series.length; i += 1) {
      const b = document.createElement("div");
      b.className = "palette-preview-bar";
      b.style.height = heights[i % heights.length] + "%";
      b.style.background = series[i];
      b.title = t("palette_role_series") + " " + (i + 1) + " (" + series[i] + ")";
      bars.appendChild(b);
    }
    surface.appendChild(bars);

    const badges = document.createElement("div");
    badges.className = "palette-preview-badges";
    for (const [label, col] of [
      [t("palette_role_positive") + " +14%", variant.positive],
      [t("palette_role_negative") + " -6%", variant.negative],
      [t("palette_role_neutral") + " 0%", variant.neutral],
    ]) {
      const pill = document.createElement("span");
      pill.className = "palette-preview-pill";
      pill.style.border = "1px solid " + col;
      pill.style.color = col;
      pill.textContent = label;
      badges.appendChild(pill);
    }
    surface.appendChild(badges);

    const seq = document.createElement("div");
    seq.className = "palette-preview-scale";
    seq.title = t("palette_role_scales_seq");
    seq.style.background = "linear-gradient(90deg, " + variant.scales.sequential.join(", ") + ")";
    surface.appendChild(seq);

    const divg = document.createElement("div");
    divg.className = "palette-preview-scale";
    divg.title = t("palette_role_scales_div");
    divg.style.background = "linear-gradient(90deg, " + variant.scales.diverging.join(", ") + ")";
    surface.appendChild(divg);

    box.appendChild(surface);
    return box;
  }

  function renderPaletteModal() {
    if (!paletteModalBody || !paletteDraft) return;
    paletteModalBody.replaceChildren();
    const all = allKnownPalettes();
    const activeDashPalId = currentDashboard.palette && currentDashboard.palette.id;
    const isReadOnly = Boolean(paletteDraft.builtin);

    // Sidebar
    const sidebar = document.createElement("div");
    sidebar.className = "palette-sidebar";

    const list = document.createElement("div");
    list.className = "palette-list";
    for (const pal of all) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "palette-item" + (pal.id === paletteSelectedId ? " selected" : "");
      const top = document.createElement("div");
      top.className = "palette-item-top";
      const nameSpan = document.createElement("span");
      nameSpan.textContent = pal.name;
      top.appendChild(nameSpan);
      if (pal.id === activeDashPalId) {
        const badge = document.createElement("span");
        badge.className = "editor-badge ok";
        badge.textContent = t("palette_active_badge");
        top.appendChild(badge);
      } else if (pal.builtin) {
        const badge = document.createElement("span");
        badge.className = "editor-badge warn";
        badge.textContent = t("palette_builtin_badge");
        top.appendChild(badge);
      }
      btn.appendChild(top);

      const dots = document.createElement("div");
      dots.className = "palette-dots";
      const previewCols = [pal.light.background, pal.light.accent, pal.light.positive, pal.light.negative]
        .concat((pal.light.series || []).slice(0, 4));
      for (const c of previewCols) {
        const d = document.createElement("span");
        d.className = "palette-dot";
        d.style.background = c;
        dots.appendChild(d);
      }
      btn.appendChild(dots);
      btn.addEventListener("click", function () {
        paletteSelectedId = pal.id;
        paletteDraft = deepClone(pal);
        renderPaletteModal();
      });
      list.appendChild(btn);
    }
    sidebar.appendChild(list);

    const sideActions = document.createElement("div");
    sideActions.className = "palette-sidebar-actions";

    const btnNew = document.createElement("button");
    btnNew.type = "button";
    btnNew.className = "editor-btn";
    btnNew.textContent = t("palette_new");
    btnNew.addEventListener("click", function () {
      const fresh = defaultPaletteClone();
      fresh.id = "pal-" + newUuidV4().slice(0, 8);
      fresh.name = t("palette_new");
      fresh.builtin = false;
      paletteLibrary.push(fresh);
      paletteSelectedId = fresh.id;
      paletteDraft = deepClone(fresh);
      renderPaletteModal();
    });
    sideActions.appendChild(btnNew);

    const btnDup = document.createElement("button");
    btnDup.type = "button";
    btnDup.className = "editor-btn";
    btnDup.textContent = t("palette_duplicate");
    btnDup.addEventListener("click", function () {
      const copy = deepClone(paletteDraft);
      copy.id = "pal-" + newUuidV4().slice(0, 8);
      copy.name = (copy.name || "Paleta") + " (cópia)";
      copy.builtin = false;
      paletteLibrary.push(copy);
      paletteSelectedId = copy.id;
      paletteDraft = deepClone(copy);
      renderPaletteModal();
    });
    sideActions.appendChild(btnDup);

    const importFileIn = document.createElement("input");
    importFileIn.type = "file";
    importFileIn.id = "palette-import-input";
    importFileIn.className = "hidden";
    importFileIn.accept = ".json,application/json";
    importFileIn.addEventListener("change", function () {
      const file = importFileIn.files && importFileIn.files[0];
      if (!file) return;
      const reader = new FileReader();
      reader.onload = async function () {
        try {
          const parsed = JSON.parse(String(reader.result || ""));
          const api = viewerApi();
          const isHex = function (c) { return Boolean(api && api.normalizeHexColor(c)); };
          const validVariant = function (v) {
            return (
              v &&
              isHex(v.background) &&
              isHex(v.surface) &&
              isHex(v.text) &&
              isHex(v.accent) &&
              isHex(v.positive) &&
              isHex(v.negative) &&
              isHex(v.neutral) &&
              Array.isArray(v.series) &&
              v.series.length >= 2 &&
              v.series.length <= 12 &&
              v.series.every(isHex) &&
              v.scales &&
              Array.isArray(v.scales.sequential) &&
              v.scales.sequential.length >= 2 &&
              v.scales.sequential.every(isHex) &&
              Array.isArray(v.scales.diverging) &&
              v.scales.diverging.length === 3 &&
              v.scales.diverging.every(isHex)
            );
          };
          if (
            !parsed ||
            parsed.schema !== PALETTE_EXPORT_SCHEMA ||
            parsed.version !== PALETTE_EXPORT_VERSION ||
            !parsed.palette ||
            typeof parsed.palette.name !== "string" ||
            !parsed.palette.name.trim() ||
            !validVariant(parsed.palette.light) ||
            !validVariant(parsed.palette.dark)
          ) {
            throw new Error("invalid schema");
          }
          const imp = deepClone(parsed.palette);
          imp.builtin = false;
          if (!imp.id || paletteLibrary.some(function (p) { return p.id === imp.id && p.builtin; })) {
            imp.id = "pal-" + newUuidV4().slice(0, 8);
          }
          const nextCustom = paletteLibrary
            .filter(function (p) { return !p.builtin && p.id !== imp.id; })
            .concat([imp]);
          const saved = await pushPalettesToHost(nextCustom);
          if (!saved) {
            showBanner(t("palette_import_err"), "error");
            return;
          }
          paletteSelectedId = imp.id;
          paletteDraft = deepClone(imp);
          renderPaletteModal();
          showBanner(t("palette_import_ok"), "ok");
          setTimeout(hideBanner, 3000);
        } catch (_) {
          showBanner(t("palette_import_err"), "error");
        }
      };
      reader.readAsText(file);
    });
    sideActions.appendChild(importFileIn);

    const btnImport = document.createElement("button");
    btnImport.type = "button";
    btnImport.className = "editor-btn";
    btnImport.textContent = t("palette_import_json");
    btnImport.addEventListener("click", function () {
      importFileIn.value = "";
      importFileIn.click();
    });
    sideActions.appendChild(btnImport);

    const officeFileIn = document.createElement("input");
    officeFileIn.type = "file";
    officeFileIn.id = "palette-import-office-file";
    officeFileIn.accept = ".thmx,.docx,.pptx";
    officeFileIn.style.display = "none";
    officeFileIn.addEventListener("change", async function () {
      const f = officeFileIn.files && officeFileIn.files[0];
      if (!f || !sessionToken) return;
      try {
        const ab = await f.arrayBuffer();
        const resp = await fetch("/api/palettes/import-office", {
          method: "POST",
          headers: { "X-Nestor-Token": sessionToken, "Content-Type": "application/octet-stream" },
          body: ab,
          cache: "no-store",
        });
        if (!resp.ok) {
          showBanner(t("palette_import_office_err"), "error");
          return;
        }
        const imp = await resp.json();
        imp.builtin = false;
        const nextCustom = paletteLibrary
          .filter(function (p) { return !p.builtin && p.id !== imp.id; })
          .concat([imp]);
        const saved = await pushPalettesToHost(nextCustom);
        if (!saved) {
          showBanner(t("palette_import_office_err"), "error");
          return;
        }
        paletteSelectedId = imp.id;
        paletteDraft = deepClone(imp);
        renderPaletteModal();
        showBanner(t("palette_import_ok"), "ok");
        setTimeout(hideBanner, 3000);
      } catch (_) {
        showBanner(t("palette_import_office_err"), "error");
      }
    });
    sideActions.appendChild(officeFileIn);

    const btnImportOffice = document.createElement("button");
    btnImportOffice.type = "button";
    btnImportOffice.className = "editor-btn";
    btnImportOffice.textContent = t("palette_import_office");
    btnImportOffice.addEventListener("click", function () {
      officeFileIn.value = "";
      officeFileIn.click();
    });
    sideActions.appendChild(btnImportOffice);

    const btnExport = document.createElement("button");
    btnExport.type = "button";
    btnExport.className = "editor-btn";
    btnExport.textContent = t("palette_export_json");
    btnExport.addEventListener("click", function () {
      const payload = {
        schema: PALETTE_EXPORT_SCHEMA,
        version: PALETTE_EXPORT_VERSION,
        palette: Object.assign(deepClone(paletteDraft), { builtin: false }),
      };
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      const slug = (paletteDraft.name || "paleta").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      a.download = "nestor-palette-" + (slug || "custom") + ".json";
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
    });
    sideActions.appendChild(btnExport);

    sidebar.appendChild(sideActions);

    if (!isReadOnly) {
      const btnDel = document.createElement("button");
      btnDel.type = "button";
      btnDel.className = "editor-btn danger";
      btnDel.textContent = t("palette_delete");
      btnDel.addEventListener("click", function () {
        const delId = paletteDraft.id;
        paletteLibrary = paletteLibrary.filter(function (p) { return p.id !== delId; });
        pushPalettesToHost(paletteLibrary.filter(function (p) { return !p.builtin; }));
        const next = paletteLibrary[0] || defaultPaletteClone();
        paletteSelectedId = next.id;
        paletteDraft = deepClone(next);
        renderPaletteModal();
      });
      sidebar.appendChild(btnDel);
    }

    paletteModalBody.appendChild(sidebar);

    // Editor pane
    const pane = document.createElement("div");
    pane.className = "palette-editor-pane";

    const previewHost = document.createElement("div");
    const contrastHost = document.createElement("div");
    const vObj = paletteEditVariant === "dark" ? paletteDraft.dark : paletteDraft.light;

    function refreshPalettePreviewAndContrast() {
      previewHost.replaceChildren(renderPalettePreview(vObj));
      const api = viewerApi();
      const warnings = api && typeof api.checkPaletteContrast === "function"
        ? api.checkPaletteContrast(paletteDraft)
        : [];
      const contrastBox = document.createElement("div");
      if (warnings.length === 0) {
        contrastBox.className = "preflight-alert ok";
        contrastBox.textContent = t("palette_contrast_ok");
      } else {
        contrastBox.className = "preflight-alert";
        contrastBox.appendChild(document.createTextNode(t("palette_contrast_warn", warnings.length)));
        const ul = document.createElement("ul");
        ul.className = "palette-contrast-list";
        for (const w of warnings.slice(0, 6)) {
          const li = document.createElement("li");
          li.textContent = w.variant + " · " + w.pair + ": " + w.ratio.toFixed(2) + ":1 (< " + w.min_recommended + ":1)";
          ul.appendChild(li);
        }
        contrastBox.appendChild(ul);
      }
      contrastHost.replaceChildren(contrastBox);
    }

    const nameIn = document.createElement("input");
    nameIn.className = "prop-input";
    nameIn.value = paletteDraft.name || "";
    nameIn.disabled = isReadOnly;
    nameIn.addEventListener("input", function () {
      paletteDraft.name = nameIn.value;
      refreshPalettePreviewAndContrast();
    });
    pane.appendChild(makePropGroup(t("palette_name"), nameIn));

    const tabs = document.createElement("div");
    tabs.className = "palette-tabs";
    for (const [vKey, lblKey] of [["light", "palette_variant_light"], ["dark", "palette_variant_dark"]]) {
      const tb = document.createElement("button");
      tb.type = "button";
      tb.className = "palette-tab" + (paletteEditVariant === vKey ? " active" : "");
      tb.textContent = t(lblKey);
      tb.addEventListener("click", function () {
        paletteEditVariant = vKey;
        renderPaletteModal();
      });
      tabs.appendChild(tb);
    }
    pane.appendChild(tabs);

    const roleGrid = document.createElement("div");
    roleGrid.className = "palette-role-grid";
    const roleFields = [
      ["background", "palette_role_background"],
      ["surface", "palette_role_surface"],
      ["text", "palette_role_text"],
      ["accent", "palette_role_accent"],
      ["positive", "palette_role_positive"],
      ["negative", "palette_role_negative"],
      ["neutral", "palette_role_neutral"],
    ];
    for (const [field, lblKey] of roleFields) {
      const cell = document.createElement("label");
      cell.className = "palette-color-cell";
      const inp = document.createElement("input");
      inp.type = "color";
      inp.value = vObj[field] || "#000000";
      inp.disabled = isReadOnly;
      inp.addEventListener("input", function () {
        vObj[field] = inp.value.toUpperCase();
        refreshPalettePreviewAndContrast();
      });
      const txt = document.createElement("span");
      txt.style.fontSize = "12px";
      txt.textContent = t(lblKey);
      cell.appendChild(inp);
      cell.appendChild(txt);
      roleGrid.appendChild(cell);
    }
    pane.appendChild(roleGrid);

    // Series colors
    const seriesWrap = document.createElement("div");
    seriesWrap.className = "palette-series-list";
    for (let i = 0; i < vObj.series.length; i += 1) {
      const cell = document.createElement("div");
      cell.className = "palette-color-cell";
      const inp = document.createElement("input");
      inp.type = "color";
      inp.value = vObj.series[i];
      inp.disabled = isReadOnly;
      inp.addEventListener("input", function () {
        vObj.series[i] = inp.value.toUpperCase();
        refreshPalettePreviewAndContrast();
      });
      cell.appendChild(inp);
      if (!isReadOnly && vObj.series.length > 2) {
        const rm = document.createElement("button");
        rm.type = "button";
        rm.className = "editor-btn";
        rm.style.padding = "2px 6px";
        rm.textContent = "×";
        rm.title = t("palette_remove_series");
        rm.addEventListener("click", function () {
          vObj.series.splice(i, 1);
          renderPaletteModal();
        });
        cell.appendChild(rm);
      }
      seriesWrap.appendChild(cell);
    }
    if (!isReadOnly && vObj.series.length < 12) {
      const addBtn = document.createElement("button");
      addBtn.type = "button";
      addBtn.className = "editor-btn";
      addBtn.textContent = t("palette_add_series");
      addBtn.addEventListener("click", function () {
        vObj.series.push(vObj.accent);
        renderPaletteModal();
      });
      seriesWrap.appendChild(addBtn);
    }
    pane.appendChild(makePropGroup(t("palette_role_series"), seriesWrap));

    // Scales (sequential + diverging)
    const scalesRow = document.createElement("div");
    scalesRow.className = "prop-row";
    for (const [sKey, lblKey] of [["sequential", "palette_role_scales_seq"], ["diverging", "palette_role_scales_div"]]) {
      const sList = document.createElement("div");
      sList.className = "palette-series-list";
      const arr = vObj.scales[sKey];
      for (let i = 0; i < arr.length; i += 1) {
        const inp = document.createElement("input");
        inp.type = "color";
        inp.value = arr[i];
        inp.disabled = isReadOnly;
        inp.addEventListener("input", function () {
          arr[i] = inp.value.toUpperCase();
          refreshPalettePreviewAndContrast();
        });
        sList.appendChild(inp);
      }
      scalesRow.appendChild(makePropGroup(t(lblKey), sList));
    }
    pane.appendChild(scalesRow);

    // Live Preview + WCAG Contrast Warnings (atualizados sem destruir os inputs ativos)
    pane.appendChild(makePropGroup(t("palette_preview_title"), previewHost));
    pane.appendChild(contrastHost);
    refreshPalettePreviewAndContrast();

    // Footer actions
    const footer = document.createElement("div");
    footer.className = "palette-footer-actions";

    if (!isReadOnly) {
      const saveLibBtn = document.createElement("button");
      saveLibBtn.type = "button";
      saveLibBtn.className = "editor-btn";
      saveLibBtn.textContent = t("palette_save_library");
      saveLibBtn.addEventListener("click", async function () {
        const clean = deepClone(paletteDraft);
        clean.builtin = false;
        clean.name = (clean.name || "").trim() || t("palette_new");
        const idx = paletteLibrary.findIndex(function (p) { return p.id === clean.id; });
        if (idx >= 0) paletteLibrary[idx] = clean;
        else paletteLibrary.push(clean);
        await pushPalettesToHost(paletteLibrary.filter(function (p) { return !p.builtin; }));
        // If this palette is currently active in the dashboard, also update the embedded copy in .eda
        if (currentDashboard.palette && currentDashboard.palette.id === clean.id) {
          commitDashboardMutation(function (d) { d.palette = deepClone(clean); });
        }
        renderPaletteModal();
      });
      footer.appendChild(saveLibBtn);
    }

    const applyBtn = document.createElement("button");
    applyBtn.type = "button";
    applyBtn.className = "editor-btn primary";
    applyBtn.textContent = t("palette_apply");
    applyBtn.addEventListener("click", async function () {
      const clean = deepClone(paletteDraft);
      clean.name = (clean.name || "").trim() || t("palette_new");
      if (!clean.builtin) {
        const idx = paletteLibrary.findIndex(function (p) { return p.id === clean.id; });
        if (idx >= 0) paletteLibrary[idx] = clean;
        else paletteLibrary.push(clean);
        await pushPalettesToHost(paletteLibrary.filter(function (p) { return !p.builtin; }));
      }
      commitDashboardMutation(function (d) { d.palette = deepClone(clean); });
      closePaletteModal();
    });
    footer.appendChild(applyBtn);

    pane.appendChild(footer);
    paletteModalBody.appendChild(pane);
  }

  /* ===========================
   * Render Combined Canvas + Inspector
   * =========================== */

  function renderAll() {
    if (chkRespectFilter) {
      chkRespectFilter.checked = Boolean(currentDashboard.respect_sheet_filter);
    }
    const api = viewerApi();
    if (api && typeof api.renderDashboard === "function") {
      const sheetNameMap = new Map();
      for (const s of availableSheets) {
        sheetNameMap.set(s.sheet_id, s.sheet_name);
      }
      api.renderDashboard(viewerHost, {
        dashboard: currentDashboard,
        store: activeStore,
        issues: currentIssues,
        selections,
        expandedSet,
        activePageId,
        printAllPages: editorPrintingAll,
        strings: uiStrings,
        mode: "editor",
        isMultiSheet,
        sheetNameMap,
        selectedWidgetId,
        callbacks: {
          onSelectPage: function (pid) {
            activePageId = pid;
            renderAll();
          },
          onAddPage: function () {
            const newId = "page-" + newUuidV4().slice(0, 8);
            commitDashboardMutation(function (d) {
              if (!Array.isArray(d.pages) || d.pages.length === 0) {
                const p1Id = "page-" + newUuidV4().slice(0, 8);
                d.pages = [{ id: p1Id, name: t("page_default_name", 1) }];
                for (const w of d.widgets) {
                  if (!w.page_id) w.page_id = p1Id;
                }
              }
              d.pages.push({ id: newId, name: t("page_default_name", d.pages.length + 1) });
            });
            activePageId = newId;
            renderAll();
          },
          onRenamePage: function (pid) {
            const cur = (currentDashboard.pages || []).find(function (p) { return p.id === pid; });
            if (!cur) return;
            const nextName = window.prompt(t("btn_rename_page"), cur.name);
            if (nextName && nextName.trim()) {
              commitDashboardMutation(function (d) {
                const pg = (d.pages || []).find(function (p) { return p.id === pid; });
                if (pg) pg.name = nextName.trim();
              });
            }
          },
          onDuplicatePage: function (pid) {
            const newId = "page-" + newUuidV4().slice(0, 8);
            commitDashboardMutation(function (d) {
              if (!Array.isArray(d.pages) || d.pages.length === 0) {
                const p1Id = "page-" + newUuidV4().slice(0, 8);
                d.pages = [{ id: p1Id, name: t("page_default_name", 1) }];
                for (const w of d.widgets) {
                  if (!w.page_id) w.page_id = p1Id;
                }
                pid = p1Id;
              }
              const srcIdx = d.pages.findIndex(function (p) { return p.id === pid; });
              if (srcIdx < 0) return;
              const srcPg = d.pages[srcIdx];
              const newPg = { id: newId, name: t("page_copy_suffix", srcPg.name) };
              d.pages.splice(srcIdx + 1, 0, newPg);
              const clones = [];
              for (const w of d.widgets) {
                const wPid = w.page_id || d.pages[0].id;
                if (wPid === pid) {
                  const copy = deepClone(w);
                  copy.id = newUuidV4();
                  copy.page_id = newId;
                  clones.push(copy);
                }
              }
              for (const c of clones) d.widgets.push(c);
            });
            activePageId = newId;
            renderAll();
          },
          onReorderPage: function (pid, delta) {
            commitDashboardMutation(function (d) {
              if (!Array.isArray(d.pages) || d.pages.length < 2) return;
              const idx = d.pages.findIndex(function (p) { return p.id === pid; });
              const nextIdx = idx + delta;
              if (idx < 0 || nextIdx < 0 || nextIdx >= d.pages.length) return;
              const tmp = d.pages[idx];
              d.pages[idx] = d.pages[nextIdx];
              d.pages[nextIdx] = tmp;
            });
          },
          onDeletePage: function (pid) {
            const pgs = currentDashboard.pages || [];
            if (pgs.length <= 1) return;
            const remaining = pgs.filter(function (p) { return p.id !== pid; });
            activePageId = remaining[0].id;
            commitDashboardMutation(function (d) {
              d.pages = (d.pages || []).filter(function (p) { return p.id !== pid; });
              d.widgets = d.widgets.filter(function (w) { return w.page_id !== pid; });
            });
          },
          onDecalToggled: function () {
            renderAll();
          },
          onSelectWidget: function (wid) {
            if (selectedWidgetId !== wid) {
              selectedWidgetId = wid;
              // Atualiza apenas o destaque visual e o inspetor sem reconstruir o DOM/ECharts no pointerdown
              // (evita destruir o canvas antes que o evento `click` da barra/linha seja disparado).
              if (viewerHost) {
                const cards = viewerHost.querySelectorAll(".ndv-widget");
                for (let i = 0; i < cards.length; i += 1) {
                  cards[i].classList.toggle("selected", cards[i].dataset.widgetId === wid);
                }
              }
              renderInspector();
            }
          },
          onStartDrag: function (wid, ev, gridEl, cardEl) {
            startPointerOp("drag", wid, ev, gridEl, cardEl);
          },
          onStartResize: function (wid, ev, gridEl, cardEl) {
            startPointerOp("resize", wid, ev, gridEl, cardEl);
          },
          onToggleSelection: function (bIdx, entry) {
            if (api && typeof api.toggleEmitterSelection === "function") {
              selections = api.toggleEmitterSelection(
                selections,
                Object.assign({ blockIdx: bIdx }, entry)
              );
            }
            renderAll();
          },
          onSetFilterSelection: function (entry) {
            if (api && typeof api.setFilterWidgetSelection === "function") {
              selections = api.setFilterWidgetSelection(selections, entry);
            }
            renderAll();
          },
          onRemoveSelection: function (entry) {
            if (api && typeof api.removeEmitterSelection === "function") {
              selections = api.removeEmitterSelection(
                selections,
                entry.sourceWidgetId,
                entry.blockIdx,
                entry.sheetId
              );
            }
            renderAll();
          },
          onClearSelectionLevel: function (bIdx) {
            if (api && typeof api.removeEmitterSelection === "function") {
              selections = api.removeEmitterSelection(selections, null, bIdx, null);
            }
            renderAll();
          },
          onClearAllSelections: function () {
            selections = api && typeof api.createSelectionState === "function"
              ? api.createSelectionState()
              : [];
            renderAll();
          },
          onToggleExpand: function (key, nextVal) {
            expandedSet.set(key, nextVal);
            renderAll();
          },
        },
      });
    }
    renderInspector();
  }

  /* ===========================
   * Export HTML Preflight Modal
   * =========================== */

  async function openExportPreflightModal() {
    if (!exportModal || !exportPreflightBody) return;
    if (exportModalTitle) exportModalTitle.textContent = t("export_modal_title");
    if (btnExportCancel) btnExportCancel.textContent = t("export_modal_cancel");
    if (btnExportConfirm) btnExportConfirm.textContent = t("export_modal_confirm");

    let pf = latestPreflight;
    if (sessionToken) {
      try {
        const resp = await fetch("/api/export/preflight", {
          headers: { "X-Nestor-Token": sessionToken },
          cache: "no-store",
        });
        if (resp.ok) {
          pf = await resp.json();
          latestPreflight = pf;
        }
      } catch (_) {}
    }

    exportPreflightBody.replaceChildren();
    const summary = document.createElement("p");
    summary.style.margin = "0";
    if (pf) {
      const kib = (pf.estimated_html_bytes / 1024).toFixed(1);
      summary.textContent = t("export_modal_summary", pf.total_rows, kib);
    } else {
      summary.textContent = t("export_modal_summary_short");
    }
    exportPreflightBody.appendChild(summary);

    if (pf && Array.isArray(pf.included_sheets) && pf.included_sheets.length > 0) {
      const sheetsP = document.createElement("p");
      sheetsP.className = "preflight-sheets";
      sheetsP.style.margin = "4px 0 0";
      sheetsP.style.fontWeight = "600";
      sheetsP.textContent = t("export_modal_sheets_list", pf.included_sheets.join(", "));
      exportPreflightBody.appendChild(sheetsP);
    }

    if (pf && Array.isArray(pf.included_fields) && pf.included_fields.length > 0) {
      const fieldsDiv = document.createElement("div");
      fieldsDiv.className = "preflight-fields";
      fieldsDiv.style.margin = "8px 0 0";
      fieldsDiv.style.fontSize = "12px";
      const ft = document.createElement("div");
      ft.style.fontWeight = "600";
      ft.textContent = t("preflight_fields_title");
      fieldsDiv.appendChild(ft);
      const ul = document.createElement("ul");
      ul.style.margin = "4px 0 0 16px";
      ul.style.padding = "0";
      for (const sf of pf.included_fields) {
        const li = document.createElement("li");
        li.textContent = sf.sheet_name + ": " + (Array.isArray(sf.fields) && sf.fields.length > 0 ? sf.fields.join(", ") : "—");
        ul.appendChild(li);
      }
      fieldsDiv.appendChild(ul);
      exportPreflightBody.appendChild(fieldsDiv);
    }

    if (pf && pf.size_breakdown) {
      const bd = pf.size_breakdown;
      const bdDiv = document.createElement("div");
      bdDiv.className = "preflight-breakdown";
      bdDiv.style.margin = "8px 0 0";
      bdDiv.style.fontSize = "12px";
      const bt = document.createElement("div");
      bt.style.fontWeight = "600";
      bt.textContent = t("preflight_breakdown_title");
      bdDiv.appendChild(bt);
      const ul = document.createElement("ul");
      ul.style.margin = "4px 0 0 16px";
      ul.style.padding = "0";
      const parts = [
        ["preflight_part_viewer", bd.viewer_bytes || 0],
        ["preflight_part_echarts", bd.echarts_bytes || 0],
        ["preflight_part_images", bd.images_bytes || 0],
        ["preflight_part_data", bd.data_bytes || 0],
      ];
      for (const [key, bytes] of parts) {
        const li = document.createElement("li");
        li.textContent = t(key, (bytes / 1024).toFixed(1));
        ul.appendChild(li);
      }
      bdDiv.appendChild(ul);
      exportPreflightBody.appendChild(bdDiv);
    }

    if (pf && !pf.respect_sheet_filter && pf.hidden_records_included > 0) {
      const a = document.createElement("div");
      a.className = "preflight-alert";
      a.textContent = t("export_modal_hidden_filter_warn", pf.hidden_records_included);
      exportPreflightBody.appendChild(a);
    }

    if (pf && Array.isArray(pf.issues) && pf.issues.length > 0) {
      const a = document.createElement("div");
      a.className = "preflight-alert danger";
      a.textContent = t("export_modal_issues_warn", pf.issues.length);
      exportPreflightBody.appendChild(a);
    }

    if (pf && (pf.large_file_warning || pf.large_records_warning)) {
      const a = document.createElement("div");
      a.className = "preflight-alert";
      a.textContent = t("export_modal_large_warn");
      exportPreflightBody.appendChild(a);
    }

    exportModal.classList.remove("hidden");
  }

  /* ===========================
   * Auth, Snapshot Fetch & WebSocket
   * =========================== */

  function extractBootstrapTokenFromHash() {
    const rawHash = window.location.hash || "";
    if (!rawHash) return null;
    const params = new URLSearchParams(rawHash.startsWith("#") ? rawHash.slice(1) : rawHash);
    const token = params.get("bootstrap");
    try {
      window.history.replaceState(null, "", window.location.pathname || "/");
    } catch (_) {}
    return token && token.trim() ? token.trim() : null;
  }

  async function obtainSessionToken() {
    const bootstrapToken = extractBootstrapTokenFromHash();
    const existing = window.sessionStorage.getItem(SESSION_KEY);

    if (bootstrapToken) {
      const resp = await fetch("/api/auth/exchange", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ bootstrap_token: bootstrapToken }),
        cache: "no-store",
      });
      if (!resp.ok) {
        if (existing) return existing;
        throw new Error(t("err_bootstrap_invalid", resp.status));
      }
      const data = await resp.json();
      if (!data || typeof data.session_token !== "string" || !data.session_token) {
        throw new Error(t("err_auth_response"));
      }
      window.sessionStorage.setItem(SESSION_KEY, data.session_token);
      return data.session_token;
    }

    if (existing) return existing;
    throw new Error(t("err_no_session"));
  }

  async function fetchProjectedSnapshot(revision) {
    if (!sessionToken) return;
    if (snapshotAbort) snapshotAbort.abort();
    snapshotAbort = new AbortController();
    try {
      const resp = await fetch("/api/snapshot?rev=" + encodeURIComponent(String(revision || 0)), {
        method: "GET",
        headers: { "X-Nestor-Token": sessionToken },
        cache: "no-store",
        signal: snapshotAbort.signal,
      });
      if (resp.status === 204 || !resp.ok) return;
      const snap = await resp.json();
      if (activeSheetIdForHistory && snap.sheet_id && snap.sheet_id !== activeSheetIdForHistory) {
        return;
      }
      const api = viewerApi();
      if (api && typeof api.createStore === "function") {
        const wasEmpty = activeStore === null;
        activeStore = api.createStore(snap);
        if (wasEmpty && selections.length === 0 && typeof api.seedInitialFilterSelections === "function") {
          selections = api.seedInitialFilterSelections(currentDashboard, activeStore, uiStrings);
        }
        renderAll();
      }
    } catch (err) {
      if (err && err.name === "AbortError") return;
    }
  }

  function applyStringsUpdate(strings) {
    if (!strings || typeof strings !== "object") return;
    uiStrings = strings;
    applyStaticChromeTranslations();
    renderAll();
  }

  function applyEditorState(st) {
    if (!st) return;
    if (activeSheetIdForHistory !== st.sheet_id) {
      if (snapshotAbort) {
        snapshotAbort.abort();
        snapshotAbort = null;
      }
      activeSheetIdForHistory = st.sheet_id;
      activeStore = null;
      latestPreflight = null;
      undoStack = [];
      redoStack = [];
      selectedWidgetId = null;
      selections = [];
      expandedSet.clear();
      updateUndoButtons();
    }
    currentSchema = st.schema || currentSchema;
    isMultiSheet = Boolean(st.is_multi_sheet);
    availableSheets = Array.isArray(st.available_sheets) ? st.available_sheets : [];
    if (Array.isArray(st.palettes) && st.palettes.length > 0) {
      paletteLibrary = st.palettes;
    }
    if (st.dashboard) {
      currentDashboard = st.dashboard;
      if (!currentDashboard.palette) {
        currentDashboard.palette = defaultPaletteClone();
      }
    }
    currentIssues = Array.isArray(st.issues) ? st.issues : [];
    if (st.preflight !== undefined) latestPreflight = st.preflight;
    if (typeof st.stale === "boolean") setStaleIndicator(st.stale);
    renderAll();
  }

  function applyContext(ctx) {
    if (!ctx) return;
    currentContext = ctx;
    if (ctx.locale && document.documentElement) {
      document.documentElement.lang = ctx.locale;
    }
    const api = viewerApi();
    if (api) {
      api.applyTheme(Boolean(ctx.dark_mode));
      api.applyPaletteCssVars(currentDashboard.palette, Boolean(ctx.dark_mode));
    }
    const label = (ctx.sheet_name ? ctx.sheet_name + " — " : "") + "Nestor Dashboard";
    document.title = label;
    if (titleEl) titleEl.textContent = ctx.sheet_name || "Nestor Dashboard";
    if (activeStore) renderAll();
  }

  function connectWebSocket(token) {
    const wsUrl = "ws://" + window.location.host + "/ws";
    setStatusKey("warn", "status_connecting");
    ws = new WebSocket(wsUrl);

    ws.addEventListener("open", function () {
      ws.send(JSON.stringify({ type: "auth", token: token }));
    });

    ws.addEventListener("message", function (ev) {
      let msg;
      try {
        msg = JSON.parse(ev.data);
      } catch (_) {
        return;
      }
      if (!msg || typeof msg.type !== "string") return;

      switch (msg.type) {
        case "auth_ok":
          hideBanner();
          if (msg.strings) applyStringsUpdate(msg.strings);
          setStatusKey("ok", "status_connected");
          if (pingBtn) pingBtn.disabled = false;
          applyContext(msg.context);
          if (typeof msg.stale === "boolean") setStaleIndicator(msg.stale);
          if (msg.state) applyEditorState(msg.state);
          fetchProjectedSnapshot(msg.context && msg.context.data_revision);
          break;
        case "context_update":
          if (msg.strings) applyStringsUpdate(msg.strings);
          applyContext(msg.context);
          break;
        case "state_update":
          applyEditorState(msg.state);
          break;
        case "data_stale":
          setStaleIndicator(Boolean(msg.stale));
          break;
        case "snapshot_ready":
          if (typeof msg.stale === "boolean") setStaleIndicator(msg.stale);
          if (msg.preflight !== undefined) latestPreflight = msg.preflight;
          fetchProjectedSnapshot(msg.revision);
          break;
        case "action_result":
          showBanner(msg.message || (msg.ok ? t("action_done") : t("action_failed")), msg.ok ? "ok" : "error");
          if (msg.ok) setTimeout(hideBanner, 5000);
          break;
        case "focus":
          try { window.focus(); } catch (_) {}
          break;
        case "sheet_deleted":
          hostClosed = true;
          setStatusKey("err", "status_sheet_deleted");
          showBanner(t("err_sheet_deleted_banner"), "error");
          break;
        case "host_closing":
          hostClosed = true;
          setStatusKey("err", "status_host_closed");
          if (pingBtn) pingBtn.disabled = true;
          showBanner(t("err_host_closed_banner"), "");
          try { window.close(); } catch (_) {}
          break;
        default:
          break;
      }
    });

    ws.addEventListener("close", function () {
      if (pingBtn) pingBtn.disabled = true;
      if (!hostClosed) {
        setStatusKey("err", "status_disconnected");
        showBanner(t("err_ws_disconnected_banner"), "error");
      }
    });
  }

  /* ===========================
   * Toolbar & Keyboard Wiring
   * =========================== */

  function getCatalogMenuGroups() {
    return [
      {
        groupKey: "cat_cartesian",
        items: [
          { type: "cartesian", labelKey: "w_line", opts: { preset: "line" } },
          { type: "cartesian", labelKey: "w_area", opts: { preset: "area" } },
          { type: "cartesian", labelKey: "w_bar_grouped", opts: { preset: "bar_grouped" } },
          { type: "cartesian", labelKey: "w_bar_stacked", opts: { preset: "bar_stacked" } },
          { type: "cartesian", labelKey: "w_bar_stacked_100", opts: { preset: "bar_stacked_100" } },
          { type: "cartesian", labelKey: "w_combo", opts: { preset: "combo" } },
          { type: "cartesian", labelKey: "w_pareto", opts: { preset: "pareto" } },
          { type: "cartesian", labelKey: "w_s_curve", opts: { preset: "s_curve" } },
        ],
      },
      {
        groupKey: "cat_analytics",
        items: [
          { type: "pie_donut", labelKey: "w_donut", opts: { innerRadius: 50 } },
          { type: "pie_donut", labelKey: "w_pie", opts: { innerRadius: 0 } },
          { type: "waterfall", labelKey: "w_waterfall" },
          { type: "scatter", labelKey: "w_scatter" },
          { type: "gauge_bullet", labelKey: "w_bullet", opts: { variant: "bullet" } },
          { type: "gauge_bullet", labelKey: "w_gauge", opts: { variant: "gauge" } },
        ],
      },
      {
        groupKey: "cat_composition",
        items: [
          { type: "pivot_table", labelKey: "w_pivot_table" },
          { type: "treemap", labelKey: "w_treemap" },
          { type: "heatmap", labelKey: "w_heatmap" },
          { type: "funnel", labelKey: "w_funnel" },
        ],
      },
      {
        groupKey: "cat_editorial",
        items: [
          { type: "editorial_title", labelKey: "w_editorial_title" },
          { type: "editorial_text", labelKey: "w_editorial_text" },
          { type: "editorial_image", labelKey: "w_editorial_image" },
          { type: "editorial_divider", labelKey: "w_editorial_divider" },
        ],
      },
      {
        groupKey: "cat_filters",
        items: [
          { type: "filter_list", labelKey: "w_filter_list" },
          { type: "filter_date", labelKey: "w_filter_date" },
          { type: "filter_range", labelKey: "w_filter_range" },
        ],
      },
    ];
  }

  function renderCatalogMenu() {
    if (!addCatalogMenu) return;
    addCatalogMenu.replaceChildren();
    for (const grp of getCatalogMenuGroups()) {
      const h = document.createElement("div");
      h.className = "editor-dropdown-group";
      h.textContent = t(grp.groupKey);
      addCatalogMenu.appendChild(h);
      for (const it of grp.items) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "editor-dropdown-item";
        b.dataset.catalogType = it.type;
        if (it.opts && it.opts.preset) b.dataset.catalogPreset = it.opts.preset;
        b.textContent = t(it.labelKey);
        b.addEventListener("click", function () {
          addCatalogMenu.classList.add("hidden");
          addWidget(it.type, it.opts || null);
        });
        addCatalogMenu.appendChild(b);
      }
    }
  }

  if (btnAddKpi) btnAddKpi.addEventListener("click", function () { addWidget("kpi"); });
  if (btnAddBar) btnAddBar.addEventListener("click", function () { addWidget("bar_chart"); });
  if (btnAddTable) btnAddTable.addEventListener("click", function () { addWidget("nested_table"); });
  if (btnAddGantt) btnAddGantt.addEventListener("click", function () { addWidget("gantt"); });
  if (btnAddCatalog && addCatalogMenu) {
    btnAddCatalog.addEventListener("click", function (ev) {
      ev.stopPropagation();
      renderCatalogMenu();
      addCatalogMenu.classList.toggle("hidden");
    });
    document.addEventListener("click", function () {
      addCatalogMenu.classList.add("hidden");
    });
  }
  if (btnUndo) btnUndo.addEventListener("click", performUndo);
  if (btnRedo) btnRedo.addEventListener("click", performRedo);
  if (btnToggleDecal) {
    btnToggleDecal.addEventListener("click", function () {
      const api = viewerApi();
      if (!api || typeof api.isDecalEnabled !== "function" || typeof api.setDecalEnabled !== "function") return;
      const next = !api.isDecalEnabled();
      api.setDecalEnabled(next);
      btnToggleDecal.classList.toggle("active", next);
      renderAll();
    });
  }
  if (btnPalettes) btnPalettes.addEventListener("click", openPaletteModal);
  if (btnPaletteClose) btnPaletteClose.addEventListener("click", closePaletteModal);

  if (chkRespectFilter) {
    chkRespectFilter.addEventListener("change", function () {
      const checked = chkRespectFilter.checked;
      commitDashboardMutation(function (d) { d.respect_sheet_filter = checked; });
    });
  }

  if (btnSaveDoc) {
    btnSaveDoc.addEventListener("click", function () {
      if (!sessionToken) return;
      fetch("/api/save", {
        method: "POST",
        headers: { "X-Nestor-Token": sessionToken },
        cache: "no-store",
      }).catch(function () {});
    });
  }

  if (btnExportHtml) btnExportHtml.addEventListener("click", openExportPreflightModal);
  if (btnExportCancel) {
    btnExportCancel.addEventListener("click", function () {
      if (exportModal) exportModal.classList.add("hidden");
    });
  }
  if (btnExportConfirm) {
    btnExportConfirm.addEventListener("click", function () {
      if (exportModal) exportModal.classList.add("hidden");
      if (!sessionToken) return;
      fetch("/api/export/html", {
        method: "POST",
        headers: { "X-Nestor-Token": sessionToken },
        cache: "no-store",
      }).catch(function () {});
    });
  }

  if (pingBtn) {
    pingBtn.addEventListener("click", function () {
      if (!ws || ws.readyState !== WebSocket.OPEN) return;
      pingSeq += 1;
      const msg = "teste-" + pingSeq;
      ws.send(JSON.stringify({ type: "ping_host", message: msg }));
    });
  }

  document.addEventListener("keydown", function (ev) {
    const tag = ev.target && ev.target.tagName ? ev.target.tagName.toLowerCase() : "";
    const inInput = tag === "input" || tag === "textarea" || tag === "select";
    if (ev.key === "Escape") {
      closePaletteModal();
      if (exportModal) exportModal.classList.add("hidden");
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey) {
      const key = ev.key.toLowerCase();
      if (key === "z" && !ev.shiftKey && !inInput) {
        ev.preventDefault();
        performUndo();
      } else if ((key === "y" || (key === "z" && ev.shiftKey)) && !inInput) {
        ev.preventDefault();
        performRedo();
      } else if (key === "s") {
        ev.preventDefault();
        if (btnSaveDoc) btnSaveDoc.click();
      }
    } else if (ev.key === "Delete" && !inInput && selectedWidgetId) {
      const idToDel = selectedWidgetId;
      selectedWidgetId = null;
      commitDashboardMutation(function (d) {
        d.widgets = d.widgets.filter(function (w) { return w.id !== idToDel; });
      });
    } else if (
      !inInput &&
      selectedWidgetId &&
      !(ev.ctrlKey || ev.metaKey || ev.altKey) &&
      (ev.key === "ArrowLeft" || ev.key === "ArrowRight" || ev.key === "ArrowUp" || ev.key === "ArrowDown")
    ) {
      const curW = (currentDashboard.widgets || []).find(function (w) { return w.id === selectedWidgetId; });
      if (!curW || !curW.layout) return;
      ev.preventDefault();
      const dx = ev.key === "ArrowLeft" ? -1 : ev.key === "ArrowRight" ? 1 : 0;
      const dy = ev.key === "ArrowUp" ? -1 : ev.key === "ArrowDown" ? 1 : 0;
      const gridCols = currentDashboard.grid_columns || 12;
      const prev = curW.layout;
      const nextLayout = ev.shiftKey
        ? {
            x: prev.x,
            y: prev.y,
            w: Math.max(1, Math.min(gridCols - prev.x, prev.w + dx)),
            h: Math.max(1, Math.min(24, prev.h + dy)),
          }
        : {
            x: Math.max(0, Math.min(gridCols - prev.w, prev.x + dx)),
            y: Math.max(0, prev.y + dy),
            w: prev.w,
            h: prev.h,
          };
      if (
        nextLayout.x === prev.x &&
        nextLayout.y === prev.y &&
        nextLayout.w === prev.w &&
        nextLayout.h === prev.h
      ) {
        return;
      }
      const targetId = selectedWidgetId;
      commitDashboardMutation(function (d) {
        const target = d.widgets.find(function (w) { return w.id === targetId; });
        if (!target) return;
        target.layout = nextLayout;
        const api = viewerApi();
        const pgs = api && typeof api.resolvePages === "function" ? api.resolvePages(d, uiStrings) : [];
        const firstPid = pgs[0] ? pgs[0].id : null;
        const myPid = target.page_id || firstPid;
        const samePage = d.widgets.filter(function (w) {
          return (w.page_id || firstPid) === myPid;
        });
        resolveCollisions(samePage, target.id, d.grid_columns || 12);
      });
    }
  });

  let editorPrintingAll = false;
  let editorSavedDarkForPrint = null;
  function enterEditorPrintMode() {
    if (editorPrintingAll && editorSavedDarkForPrint !== null) return;
    const api = viewerApi();
    editorSavedDarkForPrint = document.documentElement.getAttribute("data-theme") === "dark";
    editorPrintingAll = true;
    if (editorSavedDarkForPrint && api && typeof api.applyTheme === "function") {
      api.applyTheme(false);
    }
    renderAll();
  }
  function exitEditorPrintMode() {
    if (!editorPrintingAll && editorSavedDarkForPrint === null) return;
    const api = viewerApi();
    editorPrintingAll = false;
    if (editorSavedDarkForPrint && api && typeof api.applyTheme === "function") {
      api.applyTheme(true);
    }
    editorSavedDarkForPrint = null;
    renderAll();
  }
  window.addEventListener("beforeprint", enterEditorPrintMode);
  window.addEventListener("afterprint", exitEditorPrintMode);
  if (typeof window.matchMedia === "function") {
    const mql = window.matchMedia("print");
    const onMql = function (ev) {
      if (ev.matches) enterEditorPrintMode();
      else exitEditorPrintMode();
    };
    if (typeof mql.addEventListener === "function") mql.addEventListener("change", onMql);
    else if (typeof mql.addListener === "function") mql.addListener(onMql);
  }

  window.addEventListener("pagehide", function () {
    if (ws && ws.readyState === WebSocket.OPEN) {
      try { ws.send(JSON.stringify({ type: "page_closing" })); } catch (_) {}
    }
  });

  applyStaticChromeTranslations();

  obtainSessionToken()
    .then(function (token) {
      sessionToken = token;
      connectWebSocket(token);
    })
    .catch(function (err) {
      setStatusKey("err", "status_session_error");
      showBanner(err && err.message ? err.message : String(err), "error");
    });
})();
