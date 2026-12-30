/*
 * SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Ilton Salvador
 *
 * Shared viewer runtime for Nestor Dashboard (editor preview and standalone exported HTML).
 * Includes columnar snapshot loader, O(N) parent->children CSR index, hierarchical drill-down,
 * exact BigInt fixed-point aggregations (parity with nestor_view::AggStream), and the 4 v1
 * components: KPI card, SVG Bar Chart, virtualized Nested Table, and virtualized Gantt chart.
 */

(function (global) {
  "use strict";

  const ROW_HEIGHT = 30;
  const OVERSCAN = 8;

  const DEFAULT_PALETTE = {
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
      scales: {
        sequential: ["#E6F0F8", "#5B9BD5", "#0B4F7C"],
        diverging: ["#0072B2", "#E2E8F0", "#D55E00"],
      },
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
      scales: {
        sequential: ["#1E3448", "#3B82B6", "#9BD4F5"],
        diverging: ["#56B4E9", "#2C3545", "#E69F00"],
      },
    },
  };

  function normalizeHexColor(raw) {
    if (typeof raw !== "string") return null;
    const s = raw.trim();
    if (!s.startsWith("#")) return null;
    const h = s.slice(1);
    if (/^[0-9a-fA-F]{3}$/.test(h)) {
      return ("#" + h[0] + h[0] + h[1] + h[1] + h[2] + h[2]).toUpperCase();
    }
    if (/^[0-9a-fA-F]{6}$/.test(h)) {
      return ("#" + h).toUpperCase();
    }
    return null;
  }

  function parseHexRgb(hex) {
    const n = normalizeHexColor(hex);
    if (!n) return null;
    return [
      parseInt(n.slice(1, 3), 16),
      parseInt(n.slice(3, 5), 16),
      parseInt(n.slice(5, 7), 16),
    ];
  }

  function mixHex(hexA, hexB, weightB) {
    const a = parseHexRgb(hexA);
    const b = parseHexRgb(hexB);
    if (!a || !b) return hexA || hexB || "#808080";
    const t = Math.max(0, Math.min(1, weightB));
    const r = Math.round(a[0] * (1 - t) + b[0] * t);
    const g = Math.round(a[1] * (1 - t) + b[1] * t);
    const bl = Math.round(a[2] * (1 - t) + b[2] * t);
    return (
      "#" +
      r.toString(16).padStart(2, "0") +
      g.toString(16).padStart(2, "0") +
      bl.toString(16).padStart(2, "0")
    ).toUpperCase();
  }

  function relativeLuminance(rgb) {
    function ch(c) {
      const s = c / 255.0;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    }
    return 0.2126 * ch(rgb[0]) + 0.7152 * ch(rgb[1]) + 0.0722 * ch(rgb[2]);
  }

  function wcagContrastRatio(fg, bg) {
    const a = parseHexRgb(fg);
    const b = parseHexRgb(bg);
    if (!a || !b) return null;
    const l1 = relativeLuminance(a);
    const l2 = relativeLuminance(b);
    const hi = Math.max(l1, l2);
    const lo = Math.min(l1, l2);
    return (hi + 0.05) / (lo + 0.05);
  }

  function checkPaletteContrast(palette) {
    const pal = palette && palette.light && palette.dark ? palette : DEFAULT_PALETTE;
    const warnings = [];
    for (const [vName, v] of [["light", pal.light], ["dark", pal.dark]]) {
      function chk(pair, fg, bg, minRec) {
        const r = wcagContrastRatio(fg, bg);
        if (r !== null && r < minRec) {
          warnings.push({
            variant: vName,
            pair,
            ratio: Math.round(r * 100) / 100,
            min_recommended: minRec,
          });
        }
      }
      chk("text/surface", v.text, v.surface, 4.5);
      chk("text/background", v.text, v.background, 4.5);
      chk("accent/surface", v.accent, v.surface, 3.0);
      chk("positive/surface", v.positive, v.surface, 3.0);
      chk("negative/surface", v.negative, v.surface, 3.0);
      chk("neutral/surface", v.neutral, v.surface, 3.0);
      const series = Array.isArray(v.series) ? v.series : [];
      for (let i = 0; i < series.length; i += 1) {
        chk("series_" + i + "/surface", series[i], v.surface, 3.0);
      }
    }
    return warnings;
  }

  function getActivePaletteVariant(palette, darkMode) {
    const pal = palette && palette.light && palette.dark ? palette : DEFAULT_PALETTE;
    return darkMode ? pal.dark : pal.light;
  }

  function resolveColorRole(role, variant) {
    const v = variant || DEFAULT_PALETTE.light;
    switch (role) {
      case "background": return v.background;
      case "surface": return v.surface;
      case "text": return v.text;
      case "accent": return v.accent;
      case "positive": return v.positive;
      case "negative": return v.negative;
      case "neutral": return v.neutral;
      default: {
        if (typeof role === "string" && role.startsWith("series_")) {
          const idx = parseInt(role.slice(7), 10);
          if (Number.isFinite(idx) && Array.isArray(v.series) && v.series.length > 0) {
            return v.series[((idx % v.series.length) + v.series.length) % v.series.length];
          }
        }
        return v.accent;
      }
    }
  }

  function resolveColorBinding(binding, fallbackRole, variant) {
    if (binding && typeof binding === "object") {
      if (binding.mode === "fixed") {
        const norm = normalizeHexColor(binding.color);
        if (norm) return norm;
      } else if (binding.mode === "role" && binding.role) {
        return resolveColorRole(binding.role, variant);
      }
    }
    return resolveColorRole(fallbackRole || "accent", variant);
  }

  function isDarkModeActive() {
    return typeof document !== "undefined" &&
      document.documentElement &&
      document.documentElement.getAttribute("data-theme") === "dark";
  }

  function applyPaletteCssVars(palette, darkMode) {
    if (typeof document === "undefined" || !document.documentElement) return;
    const isDark = darkMode !== undefined ? Boolean(darkMode) : isDarkModeActive();
    const v = getActivePaletteVariant(palette, isDark);
    const rootStyle = document.documentElement.style;
    const surfaceAlt = mixHex(v.surface, v.text, isDark ? 0.08 : 0.045);
    const surfaceHover = mixHex(v.surface, v.text, isDark ? 0.14 : 0.08);
    const border = mixHex(v.surface, v.text, isDark ? 0.18 : 0.15);
    const borderStrong = mixHex(v.surface, v.text, isDark ? 0.30 : 0.28);
    const textMuted = mixHex(v.text, v.surface, 0.36);
    const accentSoft = mixHex(v.surface, v.accent, isDark ? 0.22 : 0.13);
    const accentBorder = mixHex(v.surface, v.accent, isDark ? 0.50 : 0.42);
    const dangerBg = mixHex(v.surface, v.negative, isDark ? 0.24 : 0.12);
    const warnColor = isDark ? "#F2C97D" : "#8A5A00";
    const warnBg = mixHex(v.surface, warnColor, isDark ? 0.22 : 0.14);

    rootStyle.setProperty("--bg", v.background);
    rootStyle.setProperty("--surface", v.surface);
    rootStyle.setProperty("--surface-alt", surfaceAlt);
    rootStyle.setProperty("--surface-hover", surfaceHover);
    rootStyle.setProperty("--border", border);
    rootStyle.setProperty("--border-strong", borderStrong);
    rootStyle.setProperty("--text", v.text);
    rootStyle.setProperty("--text-muted", textMuted);
    rootStyle.setProperty("--accent", v.accent);
    rootStyle.setProperty("--accent-soft", accentSoft);
    rootStyle.setProperty("--accent-border", accentBorder);
    rootStyle.setProperty("--positive", v.positive);
    rootStyle.setProperty("--negative", v.negative);
    rootStyle.setProperty("--neutral", v.neutral);
    rootStyle.setProperty("--bar-fill", (v.series && v.series[0]) || v.accent);
    rootStyle.setProperty("--bar-fill-hover", v.accent);
    rootStyle.setProperty("--gantt-done", v.positive);
    rootStyle.setProperty("--gantt-rem", mixHex(v.surface, v.neutral, isDark ? 0.55 : 0.35));
    rootStyle.setProperty("--gantt-zero", mixHex(v.surface, v.accent, isDark ? 0.45 : 0.28));
    rootStyle.setProperty("--danger", v.negative);
    rootStyle.setProperty("--danger-bg", dangerBg);
    rootStyle.setProperty("--warn", warnColor);
    rootStyle.setProperty("--warn-bg", warnBg);
    if (Array.isArray(v.series)) {
      for (let i = 0; i < v.series.length; i += 1) {
        rootStyle.setProperty("--series-" + i, v.series[i]);
      }
    }
  }

  const FALLBACK_STRINGS = {
    theme_toggle: "Toggle theme",
    filter_hint: "Hierarchy filter: click a record in the table, bar chart, or Gantt to filter child levels.",
    filtered_by: "Filtered by:",
    clear_filter_level: "Remove filter at this level",
    clear_all_filters: "Clear filters",
    empty_dashboard_editor: "This dashboard is still empty.",
    empty_dashboard_readonly: "No components configured in this dashboard.",
    loading_data: "Loading data...",
    waiting_block_data: "Waiting for block data...",
    select_category_field: "Select a category field.",
    configure_gantt_dates: "Configure Start and End columns.",
    no_records_in_filter: "No records match the current filter.",
    no_valid_dates: "No valid dates in the current filter.",
    unknown_component: "Unknown component.",
    badge_missing_block: "Block removed",
    badge_missing_field: "Field removed",
    badge_missing_sheet: "Tab removed",
    badge_incompatible_kind: "Incompatible type",
    issue_missing_block: "Block was removed from the tab (Ctrl+Z in the grid restores it automatically).",
    issue_missing_field: "Field was removed from the tab (Ctrl+Z in the grid restores it automatically).",
    issue_missing_sheet: "The source tab was deleted. Choose another source tab or remove this component.",
    issue_incompatible_kind: "Incompatible field type ({0}).",
    issue_generic: "Widget in degraded state.",
    default_kpi: "KPI",
    default_bar: "Bar Chart",
    default_table: "Nested Table",
    default_gantt: "Gantt",
    records_short: "{0} rec.",
    total_with_count: "Total ({0})",
    expand: "Expand",
    collapse: "Collapse",
    empty_value: "(Empty)",
    others_label: "Others",
    task_fallback: "Task",
    gantt_inverted_dates: "Inverted dates: {0} → {1}",
    gantt_progress: "Progress: {0}%",
    err_no_decompression: "This browser does not support DecompressionStream('gzip'). Please update your browser.",
    err_load_exported: "Failed to load exported dashboard: {0}",
    resize_hint: "Drag to resize",
    formula_errors_ignored: "{0} formula error(s) ignored",
    filter_criterion_default: "Filter: same block & children",
    filter_criterion_children: "Filter: by selected children (no proration)",
    prop_filter_by_selected_children_tip: "Shows ancestors with at least one matching child (sibling blocks follow those ancestors; no value proration).",
    multi_sheet_filter_notice: "Multi-tab dashboard: filters affect only components from the same source tab (cross-tab links coming in a future version).",
    source_sheet_prefix: "Tab: {0}",
    btn_fullscreen: "Expand / Fullscreen",
    btn_exit_fullscreen: "Exit fullscreen",
    btn_export_png: "Save image (PNG)",
    warn_neg_stacked_100: "Negative values in 100% stacked: normalized by absolute sum.",
    warn_neg_pareto: "{0} negative category(ies) omitted from Pareto.",
    pareto_cum_pct: "Cumulative %",
    scurve_planned: "Planned (cum.)",
    scurve_actual: "Actual (cum.)",
    w_line: "Line",
    w_area: "Area",
    w_bar_grouped: "Grouped Bars",
    w_bar_stacked: "Stacked Bars",
    w_bar_stacked_100: "100% Stacked Bars",
    w_combo: "Combo (Bars + Line)",
    w_pareto: "Pareto",
    w_s_curve: "S-Curve",
  };

  function tr(strings, key) {
    const src = strings && typeof strings[key] === "string" ? strings[key] : FALLBACK_STRINGS[key] || key;
    let out = String(src);
    for (let i = 2; i < arguments.length; i += 1) {
      out = out.replace("{" + (i - 2) + "}", String(arguments[i]));
    }
    return out;
  }

  function applyTheme(darkMode) {
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.setAttribute("data-theme", darkMode ? "dark" : "light");
    }
  }

  function createEl(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined && text !== null) el.textContent = String(text);
    return el;
  }

  /* ===========================
   * ECharts Instance Lifecycle
   * =========================== */

  const activeEChartsByContainer = new WeakMap();

  function disposeChartsIn(container) {
    const list = activeEChartsByContainer.get(container);
    if (!list) return;
    for (const item of list) {
      if (item.ro) {
        try { item.ro.disconnect(); } catch (_) {}
      }
      if (item.chart && typeof item.chart.dispose === "function") {
        try { item.chart.dispose(); } catch (_) {}
      }
    }
    activeEChartsByContainer.set(container, []);
  }

  function trackChartInstance(container, chart, ro) {
    let list = activeEChartsByContainer.get(container);
    if (!list) {
      list = [];
      activeEChartsByContainer.set(container, list);
    }
    list.push({ chart, ro });
  }

  function getBinding(widget, slot) {
    if (!widget || !Array.isArray(widget.bindings)) return null;
    for (let i = 0; i < widget.bindings.length; i += 1) {
      if (widget.bindings[i].slot === slot) return widget.bindings[i];
    }
    return null;
  }

  function getBindings(widget, slot) {
    if (!widget || !Array.isArray(widget.bindings)) return [];
    return widget.bindings.filter(function (b) { return b.slot === slot; });
  }

  function resolveBaseTypeId(widget) {
    if (!widget || !Array.isArray(widget.bindings)) return null;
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
    return widget.bindings[0] ? widget.bindings[0].type_id : null;
  }

  let sharedTooltip = null;
  function getTooltip() {
    if (typeof document === "undefined") return null;
    if (!sharedTooltip) {
      sharedTooltip = createEl("div", "ndv-tooltip");
      document.body.appendChild(sharedTooltip);
    }
    return sharedTooltip;
  }

  function showTooltip(text, clientX, clientY) {
    const tip = getTooltip();
    if (!tip) return;
    tip.textContent = text;
    tip.style.display = "block";
    const x = Math.min(window.innerWidth - 290, clientX + 12);
    const y = Math.min(window.innerHeight - 80, clientY + 12);
    tip.style.left = Math.max(8, x) + "px";
    tip.style.top = Math.max(8, y) + "px";
  }

  function hideTooltip() {
    const tip = getTooltip();
    if (tip) tip.style.display = "none";
  }

  function pow10BigInt(exp) {
    let p = 1n;
    for (let i = 0; i < exp; i += 1) p *= 10n;
    return p;
  }

  function bigIntToCanonicalDecimal(mantissa, scale) {
    const neg = mantissa < 0n;
    const abs = neg ? -mantissa : mantissa;
    if (scale === 0) {
      return (neg ? "-" : "") + abs.toString();
    }
    const raw = abs.toString().padStart(scale + 1, "0");
    const split = raw.length - scale;
    const intPart = raw.slice(0, split);
    const fracPart = raw.slice(split).replace(/0+$/, "");
    if (fracPart.length === 0) {
      return (neg ? "-" : "") + intPart;
    }
    return (neg ? "-" : "") + intPart + "." + fracPart;
  }

  function divideRoundedDecimal(sumMantissa, inScale, countInt, outScale) {
    if (countInt <= 0) return null;
    const count = BigInt(countInt);
    const neg = sumMantissa < 0n;
    const absSum = neg ? -sumMantissa : sumMantissa;
    let scaledNum;
    let denom;
    if (outScale >= inScale) {
      scaledNum = absSum * pow10BigInt(outScale - inScale);
      denom = count;
    } else {
      scaledNum = absSum;
      denom = count * pow10BigInt(inScale - outScale);
    }
    const q = scaledNum / denom;
    const rem = scaledNum % denom;
    const rounded = rem * 2n >= denom ? q + 1n : q;
    const signed = neg ? -rounded : rounded;
    return bigIntToCanonicalDecimal(signed, outScale);
  }

  function addThousands(intDigits, sep) {
    if (!sep || intDigits.length <= 3) return intDigits;
    let out = "";
    let rem = intDigits.length % 3;
    if (rem > 0) {
      out += intDigits.slice(0, rem);
      if (intDigits.length > rem) out += sep;
    }
    for (let i = rem; i < intDigits.length; i += 3) {
      if (i > rem) out += sep;
      out += intDigits.slice(i, i + 3);
    }
    return out;
  }

  function roundCanonicalString(canonical, decimals) {
    if (decimals === null || decimals === undefined) return canonical;
    const neg = canonical.startsWith("-");
    const clean = neg ? canonical.slice(1) : canonical;
    const parts = clean.split(".");
    const intPart = parts[0] || "0";
    const fracPart = parts[1] || "";
    const scale = fracPart.length;
    const mantissa = BigInt((intPart + fracPart).replace(/^0+(?=\d)/, "") || "0");
    const roundedStr = divideRoundedDecimal(neg ? -mantissa : mantissa, scale, 1, decimals);
    if (!roundedStr) return "0";
    if (decimals === 0) return roundedStr;
    const rNeg = roundedStr.startsWith("-");
    const rClean = rNeg ? roundedStr.slice(1) : roundedStr;
    const rParts = rClean.split(".");
    const rInt = rParts[0] || "0";
    const rFrac = (rParts[1] || "").padEnd(decimals, "0").slice(0, decimals);
    return (rNeg ? "-" : "") + rInt + "." + rFrac;
  }

  function formatNumberDisplay(canonical, fmt, snapshot) {
    if (canonical === null || canonical === undefined || canonical === "") return "—";
    const decSep = (snapshot && snapshot.decimal_sep) || ",";
    const thouSep = (snapshot && snapshot.thousands_sep) || ".";
    const hint = fmt || { style: "general" };
    let valStr = String(canonical);

    if (hint.style === "percent") {
      // Multiply by 100 in exact decimal arithmetic
      const neg = valStr.startsWith("-");
      const clean = neg ? valStr.slice(1) : valStr;
      const parts = clean.split(".");
      const intP = parts[0] || "0";
      const fracP = parts[1] || "";
      const scale = fracP.length;
      const m = BigInt((intP + fracP).replace(/^0+(?=\d)/, "") || "0");
      const decs = hint.decimals !== null && hint.decimals !== undefined ? hint.decimals : 1;
      valStr = divideRoundedDecimal(neg ? -m * 100n : m * 100n, scale, 1, decs) || "0";
      valStr = roundCanonicalString(valStr, decs);
      const p = (valStr.startsWith("-") ? valStr.slice(1) : valStr).split(".");
      const formatted =
        (valStr.startsWith("-") ? "-" : "") +
        addThousands(p[0], thouSep) +
        (p[1] !== undefined ? decSep + p[1] : "");
      return formatted + "%";
    }

    let decimals = hint.decimals;
    if (hint.style === "integer") decimals = 0;
    if (decimals !== null && decimals !== undefined) {
      valStr = roundCanonicalString(valStr, decimals);
    }

    const neg = valStr.startsWith("-");
    const clean = neg ? valStr.slice(1) : valStr;
    const parts = clean.split(".");
    const useThou =
      hint.style === "thousands" ||
      hint.style === "currency" ||
      hint.style === "accounting" ||
      hint.style === "decimal" ||
      hint.style === "integer" ||
      parts[0].length >= 4;
    const intFormatted = useThou ? addThousands(parts[0], thouSep) : parts[0];
    const body = intFormatted + (parts[1] !== undefined && parts[1].length > 0 ? decSep + parts[1] : "");

    if (hint.style === "currency" || hint.style === "accounting") {
      const sym = hint.currency_symbol || "R$";
      const prefix = neg ? "-" : "";
      return hint.currency_suffix ? prefix + body + " " + sym : prefix + sym + " " + body;
    }
    return (neg ? "-" : "") + body;
  }

  /* ===========================
   * Conditional Formatting Engine (D39)
   * =========================== */

  function interpolateScaleColor(ratio, stops) {
    const arr = Array.isArray(stops) && stops.length >= 2 ? stops : ["#dbeafe", "#2563eb"];
    const t = Math.max(0, Math.min(1, Number.isFinite(ratio) ? ratio : 0));
    const scaled = t * (arr.length - 1);
    const i0 = Math.min(arr.length - 2, Math.floor(scaled));
    const localT = scaled - i0;
    return mixHex(arr[i0], arr[i0 + 1], localT);
  }

  function evaluateConditionalFormat(valueNum, rules, variant, minV, maxV) {
    if (!Array.isArray(rules) || rules.length === 0 || !Number.isFinite(valueNum)) {
      return null;
    }
    let result = null;
    for (let i = 0; i < rules.length; i += 1) {
      const r = rules[i];
      if (!r || typeof r !== "object") continue;
      if (r.kind === "threshold") {
        const v1 = Number(r.value);
        const v2 = r.value2 !== undefined && r.value2 !== null && r.value2 !== "" ? Number(r.value2) : v1;
        if (!Number.isFinite(v1)) continue;
        let hit = false;
        if (r.op === "gt") hit = valueNum > v1;
        else if (r.op === "gte") hit = valueNum >= v1;
        else if (r.op === "lt") hit = valueNum < v1;
        else if (r.op === "lte") hit = valueNum <= v1;
        else if (r.op === "eq") hit = valueNum === v1;
        else if (r.op === "neq") hit = valueNum !== v1;
        else if (r.op === "between") hit = valueNum >= Math.min(v1, v2) && valueNum <= Math.max(v1, v2);
        if (hit) {
          const hex = r.color_role === "fixed" && r.fixed_color
            ? normalizeHexColor(r.fixed_color, variant.accent)
            : resolveColorRole(r.color_role || "positive", variant);
          result = Object.assign(result || {}, {
            fg: hex,
            bg: mixHex(variant.surface, hex, 0.16),
            matchedColor: hex,
          });
        }
      } else if (r.kind === "color_scale") {
        const stops = r.scale === "diverging"
          ? (variant.scales && variant.scales.diverging) || [variant.negative, variant.surface, variant.positive]
          : (variant.scales && variant.scales.sequential) || [variant.surface, variant.accent];
        const span = maxV - minV;
        const ratio = span > 1e-12 ? (valueNum - minV) / span : 0.5;
        const bgHex = interpolateScaleColor(ratio, stops);
        const fgHex = wcagContrastRatio(bgHex, "#ffffff") >= wcagContrastRatio(bgHex, "#0f172a") ? "#ffffff" : "#0f172a";
        result = Object.assign(result || {}, { bg: bgHex, fg: fgHex, matchedColor: bgHex });
      } else if (r.kind === "data_bar") {
        const span = maxV - minV;
        const pct = span > 1e-12 ? Math.max(0, Math.min(100, ((valueNum - Math.min(0, minV)) / Math.max(1e-12, maxV - Math.min(0, minV))) * 100)) : 50;
        const barCol = r.color_role === "fixed" && r.fixed_color
          ? normalizeHexColor(r.fixed_color, variant.accent)
          : resolveColorRole(r.color_role || "accent", variant);
        result = Object.assign(result || {}, { barPct: pct, barColor: barCol });
      }
    }
    return result;
  }

  function formatEpochDays(days, dateStyle, locale) {
    if (days === null || days === undefined || !Number.isFinite(days)) return "—";
    const ms = Math.round(days * 86400000);
    const d = new Date(ms);
    const y = d.getUTCFullYear();
    const m = String(d.getUTCMonth() + 1).padStart(2, "0");
    const day = String(d.getUTCDate()).padStart(2, "0");
    if (dateStyle === "year_only") return String(y);
    if (dateStyle === "month_year") return m + "/" + y;
    if (dateStyle === "iso" || locale === "en") return y + "-" + m + "-" + day;
    return day + "/" + m + "/" + y;
  }

  /* ===========================
   * UTC Date Grouping (D29)
   * =========================== */

  function isoWeekOfEpochDays(days) {
    const whole = Math.floor(days);
    const d = new Date(whole * 86400000);
    // Shift to nearest Thursday (ISO 8601 week belongs to the year of its Thursday)
    const dow = d.getUTCDay() || 7;
    d.setUTCDate(d.getUTCDate() + 4 - dow);
    const isoYear = d.getUTCFullYear();
    const yearStart = Date.UTC(isoYear, 0, 1);
    const isoWeek = Math.ceil((((d.getTime() - yearStart) / 86400000) + 1) / 7);
    return { isoYear, isoWeek };
  }

  function dateBucketKey(days, granularity) {
    if (days === null || days === undefined || !Number.isFinite(days)) return null;
    const whole = Math.floor(days);
    const d = new Date(whole * 86400000);
    const y = d.getUTCFullYear();
    const m = d.getUTCMonth() + 1;
    const day = d.getUTCDate();
    switch (granularity) {
      case "day":
        return String(y).padStart(4, "0") + "-" + String(m).padStart(2, "0") + "-" + String(day).padStart(2, "0");
      case "week": {
        const iw = isoWeekOfEpochDays(whole);
        return String(iw.isoYear).padStart(4, "0") + "-W" + String(iw.isoWeek).padStart(2, "0");
      }
      case "month":
        return String(y).padStart(4, "0") + "-" + String(m).padStart(2, "0");
      case "quarter":
        return String(y).padStart(4, "0") + "-Q" + String(Math.floor((m - 1) / 3) + 1);
      case "year":
        return String(y).padStart(4, "0");
      default:
        return String(y).padStart(4, "0") + "-" + String(m).padStart(2, "0") + "-" + String(day).padStart(2, "0");
    }
  }

  function formatDateBucketLabel(key, granularity, locale) {
    if (!key) return "—";
    const loc = String(locale || "en").toLowerCase();
    if (granularity === "year") return key;
    if (granularity === "quarter") {
      const m = /^(\d{4})-Q([1-4])$/.exec(key);
      if (!m) return key;
      if (loc.startsWith("zh")) return m[1] + "年Q" + m[2];
      if (loc.startsWith("en")) return "Q" + m[2] + " " + m[1];
      return "T" + m[2] + "/" + m[1];
    }
    if (granularity === "month") {
      const m = /^(\d{4})-(\d{2})$/.exec(key);
      if (!m) return key;
      if (loc.startsWith("en") || loc.startsWith("zh")) return m[1] + "-" + m[2];
      return m[2] + "/" + m[1];
    }
    if (granularity === "week") {
      const m = /^(\d{4})-W(\d{2})$/.exec(key);
      if (!m) return key;
      if (loc.startsWith("zh")) return m[1] + "年第" + m[2] + "周";
      if (loc.startsWith("en")) return "W" + m[2] + " " + m[1];
      return "S" + m[2] + "/" + m[1];
    }
    if (granularity === "day") {
      const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(key);
      if (!m) return key;
      if (loc.startsWith("en") || loc.startsWith("zh")) return key;
      return m[3] + "/" + m[2] + "/" + m[1];
    }
    return key;
  }

  function colorRgbaToCss(rgba) {
    if (!rgba) return null;
    if (typeof rgba === "string") return rgba;
    if (Array.isArray(rgba) && rgba.length >= 3) {
      const a = rgba.length >= 4 ? rgba[3] / 255 : 1;
      return "rgba(" + rgba[0] + "," + rgba[1] + "," + rgba[2] + "," + a.toFixed(2) + ")";
    }
    return null;
  }

  function buildChildrenIndex(parentCount, parentIdx) {
    const counts = new Int32Array(parentCount);
    for (let i = 0; i < parentIdx.length; i += 1) {
      const p = parentIdx[i];
      if (p >= 0 && p < parentCount) {
        counts[p] += 1;
      }
    }
    const offsets = new Int32Array(parentCount + 1);
    for (let p = 0; p < parentCount; p += 1) {
      offsets[p + 1] = offsets[p] + counts[p];
    }
    const cursor = new Int32Array(offsets);
    const rows = new Int32Array(parentIdx.length);
    for (let i = 0; i < parentIdx.length; i += 1) {
      const p = parentIdx[i];
      if (p >= 0 && p < parentCount) {
        rows[cursor[p]] = i;
        cursor[p] += 1;
      }
    }
    return { offsets, rows };
  }

  function selectionRowsArray(selEntry) {
    if (selEntry === null || selEntry === undefined) return null;
    if (typeof selEntry === "number") return [selEntry];
    if (Array.isArray(selEntry)) return selEntry;
    if (selEntry && Array.isArray(selEntry.rows)) return selEntry.rows;
    return null;
  }

  function createSelectionState() {
    return [];
  }

  function normalizeSelectionEntry(raw, fallbackBlockIdx) {
    if (raw === null || raw === undefined) return null;
    const bIdx =
      typeof raw === "object" && !Array.isArray(raw) && typeof raw.blockIdx === "number"
        ? raw.blockIdx
        : typeof fallbackBlockIdx === "number"
          ? fallbackBlockIdx
          : -1;
    if (bIdx < 0) return null;
    const rows = selectionRowsArray(raw);
    if (rows === null) return null;
    if (typeof raw === "number") {
      return {
        sheetId: null,
        blockIdx: bIdx,
        sourceWidgetId: null,
        rows: [raw],
        rowIdx: raw,
        label: null,
        widgetTitle: null,
      };
    }
    if (Array.isArray(raw)) {
      return {
        sheetId: null,
        blockIdx: bIdx,
        sourceWidgetId: null,
        rows: raw.slice(),
        rowIdx: raw.length === 1 ? raw[0] : undefined,
        label: null,
        widgetTitle: null,
      };
    }
    return {
      sheetId: raw.sheetId || null,
      blockIdx: bIdx,
      sourceWidgetId: raw.sourceWidgetId || null,
      rows: rows.slice(),
      rowIdx: raw.rowIdx !== undefined ? raw.rowIdx : undefined,
      label: raw.label !== undefined ? raw.label : null,
      widgetTitle: raw.widgetTitle || null,
      kind: raw.kind === "filter_widget" ? "filter_widget" : "cross_filter",
      pageId: raw.pageId || (raw.filterMeta && raw.filterMeta.pageId) || null,
      scope: raw.scope || (raw.filterMeta && raw.filterMeta.scope) || null,
      hideParentsWithoutMatches: Boolean(
        raw.hideParentsWithoutMatches || (raw.filterMeta && raw.filterMeta.hideParentsWithoutMatches)
      ),
      items: Array.isArray(raw.items)
        ? raw.items.map(function (it) {
            return { key: String(it.key), label: String(it.label), rows: Array.isArray(it.rows) ? it.rows.slice() : [] };
          })
        : null,
      filterMeta: raw.filterMeta ? Object.assign({}, raw.filterMeta) : null,
    };
  }

  function filterSelectionsForPage(selections, pageId, firstPageId, dashboard) {
    const list = listActiveSelections(selections);
    if (!pageId) return list;
    let widgetMap = null;
    if (dashboard && Array.isArray(dashboard.widgets)) {
      widgetMap = new Map();
      for (let i = 0; i < dashboard.widgets.length; i += 1) {
        widgetMap.set(dashboard.widgets[i].id, dashboard.widgets[i]);
      }
    }
    const out = [];
    for (let i = 0; i < list.length; i += 1) {
      const entry = list[i];
      const w = widgetMap && entry.sourceWidgetId ? widgetMap.get(entry.sourceWidgetId) : null;
      let sc = entry.scope || (entry.filterMeta && entry.filterMeta.scope) || null;
      let ep = entry.pageId || (entry.filterMeta && entry.filterMeta.pageId) || null;
      let hideParents = Boolean(entry.hideParentsWithoutMatches);
      if (w) {
        ep = w.page_id || firstPageId || ep;
        if (w.widget_type === "filter_list" || w.widget_type === "filter_date" || w.widget_type === "filter_range") {
          sc = (w.config && w.config.scope) || "page";
          hideParents = Boolean(w.config && w.config.hide_parents_without_matches);
        } else if (!sc) {
          sc = "page";
        }
      }
      if (sc !== "global" && ep && ep !== pageId) continue;
      if (hideParents !== Boolean(entry.hideParentsWithoutMatches)) {
        out.push(Object.assign({}, entry, { hideParentsWithoutMatches: hideParents }));
      } else {
        out.push(entry);
      }
    }
    return out;
  }

  function listActiveSelections(selections, sheetIdFilter) {
    if (!selections) return [];
    const out = [];
    if (Array.isArray(selections)) {
      for (let i = 0; i < selections.length; i += 1) {
        const norm = normalizeSelectionEntry(selections[i], selections[i] && selections[i].blockIdx);
        if (!norm) continue;
        if (sheetIdFilter && norm.sheetId && norm.sheetId !== sheetIdFilter) continue;
        out.push(norm);
      }
      return out;
    }
    if (typeof selections === "object") {
      const keys = Object.keys(selections);
      for (let i = 0; i < keys.length; i += 1) {
        const k = Number(keys[i]);
        if (!Number.isFinite(k)) continue;
        const norm = normalizeSelectionEntry(selections[keys[i]], k);
        if (!norm) continue;
        if (sheetIdFilter && norm.sheetId && norm.sheetId !== sheetIdFilter) continue;
        out.push(norm);
      }
    }
    return out;
  }

  function sameEmitterKey(a, b) {
    return (
      (a.sheetId || null) === (b.sheetId || null) &&
      a.blockIdx === b.blockIdx &&
      (a.sourceWidgetId || null) === (b.sourceWidgetId || null)
    );
  }

  function isSameSelection(prev, next) {
    if (prev === null || prev === undefined || next === null || next === undefined) return false;
    if (typeof prev === "number" && typeof next === "number") return prev === next;
    if (typeof prev === "object" && typeof next === "object") {
      if ((prev.sheetId || null) !== (next.sheetId || null)) return false;
      if (
        prev.blockIdx !== undefined &&
        next.blockIdx !== undefined &&
        prev.blockIdx !== next.blockIdx
      ) {
        return false;
      }
      if (prev.sourceWidgetId && next.sourceWidgetId && prev.sourceWidgetId !== next.sourceWidgetId) {
        return false;
      }
      if (prev.rowIdx !== undefined && next.rowIdx !== undefined) {
        return prev.rowIdx === next.rowIdx;
      }
      if (prev.label !== undefined && prev.label !== null && next.label !== undefined && next.label !== null) {
        return prev.label === next.label;
      }
      const rA = selectionRowsArray(prev);
      const rB = selectionRowsArray(next);
      if (rA && rB && rA.length === rB.length) {
        for (let i = 0; i < rA.length; i += 1) {
          if (rA[i] !== rB[i]) return false;
        }
        return true;
      }
    }
    return false;
  }

  function mergeUnionRows(items) {
    const seen = new Set();
    const out = [];
    for (let i = 0; i < items.length; i += 1) {
      const rs = items[i].rows || [];
      for (let j = 0; j < rs.length; j += 1) {
        if (!seen.has(rs[j])) {
          seen.add(rs[j]);
          out.push(rs[j]);
        }
      }
    }
    out.sort(function (a, b) { return a - b; });
    return out;
  }

  function formatMultiSelectionLabel(items) {
    if (!items || items.length === 0) return "";
    if (items.length === 1) return items[0].label;
    if (items.length === 2) return items[0].label + " + " + items[1].label;
    return items[0].label + ", " + items[1].label + " (+" + (items.length - 2) + ")";
  }

  function toggleEmitterSelection(selections, rawEntry, opts) {
    const next = listActiveSelections(selections);
    const entry = normalizeSelectionEntry(rawEntry, rawEntry && rawEntry.blockIdx);
    if (!entry) return next;
    const additive = Boolean((opts && opts.additive) || (rawEntry && rawEntry.additive));
    const itemKey = String(
      rawEntry && rawEntry.itemKey !== undefined && rawEntry.itemKey !== null
        ? rawEntry.itemKey
        : entry.rowIdx !== undefined
          ? "row:" + entry.rowIdx
          : entry.label || entry.rows.join(",")
    );
    const singleItem = { key: itemKey, label: entry.label || itemKey, rows: entry.rows.slice() };
    const idx = next.findIndex(function (it) {
      return sameEmitterKey(it, entry);
    });
    if (idx >= 0) {
      if (additive) {
        const cur = next[idx];
        const prevItems =
          Array.isArray(cur.items) && cur.items.length > 0
            ? cur.items.slice()
            : [
                {
                  key: cur.rowIdx !== undefined ? "row:" + cur.rowIdx : cur.label || cur.rows.join(","),
                  label: cur.label || "",
                  rows: cur.rows.slice(),
                },
              ];
        const foundIdx = prevItems.findIndex(function (x) {
          return x.key === itemKey;
        });
        if (foundIdx >= 0) {
          prevItems.splice(foundIdx, 1);
        } else {
          prevItems.push(singleItem);
        }
        if (prevItems.length === 0) {
          next.splice(idx, 1);
        } else {
          next[idx] = Object.assign({}, cur, {
            items: prevItems,
            rows: mergeUnionRows(prevItems),
            rowIdx: prevItems.length === 1 && entry.rowIdx !== undefined ? prevItems[0].rows[0] : undefined,
            label: formatMultiSelectionLabel(prevItems),
          });
        }
      } else if (isSameSelection(next[idx], entry)) {
        next.splice(idx, 1);
      } else {
        entry.items = [singleItem];
        next[idx] = entry;
      }
    } else {
      entry.items = [singleItem];
      next.push(entry);
    }
    return next;
  }

  function setFilterWidgetSelection(selections, rawEntry) {
    const next = listActiveSelections(selections);
    if (!rawEntry || !rawEntry.sourceWidgetId) return next;
    const idx = next.findIndex(function (it) {
      return (
        it.sourceWidgetId === String(rawEntry.sourceWidgetId) &&
        it.blockIdx === rawEntry.blockIdx &&
        (it.sheetId || null) === (rawEntry.sheetId ? String(rawEntry.sheetId) : null)
      );
    });
    if (rawEntry.clear) {
      if (idx >= 0) next.splice(idx, 1);
      return next;
    }
    const entry = normalizeSelectionEntry(
      Object.assign({}, rawEntry, { kind: "filter_widget" }),
      rawEntry.blockIdx
    );
    if (!entry) return next;
    if (idx >= 0) {
      next[idx] = entry;
    } else {
      next.push(entry);
    }
    return next;
  }

  function widgetRowOpts(cfg) {
    const role = (cfg && cfg.cross_filter_role) || "both";
    return {
      filterBySelectedChildren: Boolean(cfg && cfg.filter_by_selected_children),
      ignoreCrossFilters: role === "source_only" || role === "none",
    };
  }

  function widgetCanEmit(cfg) {
    const role = (cfg && cfg.cross_filter_role) || "both";
    return role !== "target_only" && role !== "none";
  }

  function parseIsoDateToEpochDays(isoStr) {
    const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(isoStr || "").trim());
    if (!m) return null;
    const ms = Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
    if (!Number.isFinite(ms)) return null;
    return Math.floor(ms / 86400000);
  }

  function epochDaysToIsoDate(days) {
    if (days === null || days === undefined || !Number.isFinite(days)) return "";
    const d = new Date(Math.floor(days) * 86400000);
    return (
      String(d.getUTCFullYear()).padStart(4, "0") +
      "-" +
      String(d.getUTCMonth() + 1).padStart(2, "0") +
      "-" +
      String(d.getUTCDate()).padStart(2, "0")
    );
  }

  function evalFilterWidgetRows(widget, wStore, filterSpec, strings, fallbackPageId) {
    const fieldBind = getBinding(widget, "field");
    if (!fieldBind || !fieldBind.field_id || !wStore) return null;
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? wStore.blockByTypeId.get(baseTid) : undefined;
    const ref = wStore.colByFieldId.get(fieldBind.field_id);
    if (bIdx === undefined || !ref) return null;
    const allowAncestor = widget.widget_type === "filter_list" || widget.widget_type === "filter_date";
    if (allowAncestor ? !wStore.isAncestorOrSelf(ref.blockIdx, bIdx) : ref.blockIdx !== bIdx) return null;
    const blk = wStore.blocks[bIdx];
    const col = wStore.blocks[ref.blockIdx].columns[ref.colIdx];
    const count = blk.row_count || 0;
    const cfg = widget.config || {};
    const emp = tr(strings || FALLBACK_STRINGS, "empty_value");
    const pageId = widget.page_id || fallbackPageId || null;
    const scope = cfg.scope || "page";
    const hideParentsWithoutMatches = Boolean(cfg.hide_parents_without_matches);

    if (widget.widget_type === "filter_list") {
      const selected = Array.isArray(filterSpec.values) ? filterSpec.values : [];
      if (selected.length === 0) return { blockIdx: bIdx, clear: true };
      const set = new Set(selected);
      const gran =
        col.values && col.values.enc === "date" && cfg.date_granularity && cfg.date_granularity !== "none"
          ? cfg.date_granularity
          : "none";
      const rows = [];
      for (let r = 0; r < count; r += 1) {
        const raw = wStore.readDimRaw(bIdx, ref, r);
        let lbl;
        if (raw === null || raw === undefined || raw === "") {
          lbl = emp;
        } else if (col.values && col.values.enc === "date") {
          lbl = gran !== "none"
            ? formatDateBucketLabel(dateBucketKey(raw, gran), gran, wStore.snapshot.locale)
            : formatEpochDays(raw, col.format && col.format.date_style, wStore.snapshot.locale);
        } else {
          lbl = String(raw);
        }
        if (set.has(lbl)) rows.push(r);
      }
      const label = selected.length === 1 ? selected[0] : selected[0] + " (+" + (selected.length - 1) + ")";
      return {
        blockIdx: bIdx,
        sheetId: wStore.snapshot.sheet_id || null,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || col.name,
        rows,
        label,
        pageId,
        scope,
        hideParentsWithoutMatches,
        filterMeta: { values: selected.slice(), scope, pageId, hideParentsWithoutMatches },
      };
    }

    if (widget.widget_type === "filter_date") {
      const startStr = filterSpec.start ? String(filterSpec.start).trim() : "";
      const endStr = filterSpec.end ? String(filterSpec.end).trim() : "";
      if (!startStr && !endStr) return { blockIdx: bIdx, clear: true };
      const startDay = startStr ? parseIsoDateToEpochDays(startStr) : null;
      const endDay = endStr ? parseIsoDateToEpochDays(endStr) : null;
      const rows = [];
      for (let r = 0; r < count; r += 1) {
        const d = col.values && col.values.enc === "date" ? wStore.readDimRaw(bIdx, ref, r) : null;
        if (d === null || d === undefined) continue;
        if (startDay !== null && d < startDay) continue;
        if (endDay !== null && d > endDay) continue;
        rows.push(r);
      }
      const lbl = (startStr || "…") + " → " + (endStr || "…");
      return {
        blockIdx: bIdx,
        sheetId: wStore.snapshot.sheet_id || null,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || col.name,
        rows,
        label: lbl,
        pageId,
        scope,
        hideParentsWithoutMatches,
        filterMeta: { start: startStr, end: endStr, scope, pageId, hideParentsWithoutMatches },
      };
    }

    if (widget.widget_type === "filter_range") {
      const hasMin = filterSpec.min !== null && filterSpec.min !== undefined && filterSpec.min !== "" && Number.isFinite(Number(filterSpec.min));
      const hasMax = filterSpec.max !== null && filterSpec.max !== undefined && filterSpec.max !== "" && Number.isFinite(Number(filterSpec.max));
      if (!hasMin && !hasMax) return { blockIdx: bIdx, clear: true };
      const minV = hasMin ? Number(filterSpec.min) : -Infinity;
      const maxV = hasMax ? Number(filterSpec.max) : Infinity;
      const rows = [];
      for (let r = 0; r < count; r += 1) {
        const raw = wStore.getRawCellDisplay(bIdx, ref.colIdx, r);
        if (raw === null || raw === undefined || raw === "") continue;
        const n = Number(raw);
        if (!Number.isFinite(n)) continue;
        if (n < minV || n > maxV) continue;
        rows.push(r);
      }
      const lbl = (hasMin ? String(minV) : "…") + " – " + (hasMax ? String(maxV) : "…");
      return {
        blockIdx: bIdx,
        sheetId: wStore.snapshot.sheet_id || null,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || col.name,
        rows,
        label: lbl,
        pageId,
        scope,
        hideParentsWithoutMatches,
        filterMeta: { min: hasMin ? minV : null, max: hasMax ? maxV : null, scope, pageId, hideParentsWithoutMatches },
      };
    }
    return null;
  }

  function seedInitialFilterSelections(dashboard, store, strings) {
    let sels = createSelectionState();
    if (!dashboard || !Array.isArray(dashboard.widgets) || !store) return sels;
    const pages = resolvePages(dashboard, strings);
    const firstPageId = pages[0] ? pages[0].id : null;
    for (const w of dashboard.widgets) {
      if (w.widget_type !== "filter_list" && w.widget_type !== "filter_date" && w.widget_type !== "filter_range") {
        continue;
      }
      const cfg = w.config || {};
      const wSheetId =
        Array.isArray(w.bindings)
          ? (w.bindings.find(function (b) { return Boolean(b.sheet_id); }) || {}).sheet_id || null
          : null;
      const wStore = store.isMultiSheet ? store.forSheet(wSheetId) : store;
      if (!wStore) continue;
      let spec = null;
      if (w.widget_type === "filter_list" && Array.isArray(cfg.initial_values) && cfg.initial_values.length > 0) {
        spec = { values: cfg.initial_values };
      } else if (w.widget_type === "filter_date" && (cfg.initial_start || cfg.initial_end)) {
        spec = { start: cfg.initial_start || "", end: cfg.initial_end || "" };
      } else if (w.widget_type === "filter_range" && ((cfg.initial_min !== null && cfg.initial_min !== undefined && cfg.initial_min !== "") || (cfg.initial_max !== null && cfg.initial_max !== undefined && cfg.initial_max !== ""))) {
        spec = { min: cfg.initial_min, max: cfg.initial_max };
      }
      if (spec) {
        const res = evalFilterWidgetRows(w, wStore, spec, strings, firstPageId);
        if (res && !res.clear) {
          sels = setFilterWidgetSelection(sels, res);
        }
      }
    }
    return sels;
  }

  function removeEmitterSelection(selections, sourceWidgetId, blockIdxOpt, sheetIdOpt) {
    const cur = listActiveSelections(selections);
    return cur.filter(function (it) {
      if (sourceWidgetId !== undefined && sourceWidgetId !== null) {
        if (it.sourceWidgetId !== sourceWidgetId) return true;
      }
      if (blockIdxOpt !== undefined && blockIdxOpt !== null && it.blockIdx !== blockIdxOpt) {
        return true;
      }
      if (sheetIdOpt !== undefined && sheetIdOpt !== null && (it.sheetId || null) !== sheetIdOpt) {
        return true;
      }
      return false;
    });
  }

  function findOwnSelection(selections, blockIdx, widgetId, sheetIdOpt) {
    const list = listActiveSelections(selections, sheetIdOpt);
    for (let i = 0; i < list.length; i += 1) {
      const it = list[i];
      if (it.blockIdx === blockIdx && it.sourceWidgetId === widgetId) {
        return it;
      }
    }
    return null;
  }

  function appendWidgetBadge(badgesEl, extraClass, text, dataAttrs) {
    if (!badgesEl) return;
    badgesEl.classList.remove("hidden");
    const pill = createEl("span", "ndv-widget-pill " + extraClass, text);
    if (dataAttrs) {
      const keys = Object.keys(dataAttrs);
      for (let i = 0; i < keys.length; i += 1) {
        pill.setAttribute(keys[i], String(dataAttrs[keys[i]]));
      }
    }
    badgesEl.appendChild(pill);
  }

  function createSingleSheetStore(snapshot) {
    const blocks = Array.isArray(snapshot.blocks) ? snapshot.blocks : [];
    const stringPool = Array.isArray(snapshot.string_pool) ? snapshot.string_pool : [];

    const childrenIndex = blocks.map(function (blk) {
      if (blk.parent_block_idx === null || blk.parent_block_idx === undefined) {
        return null;
      }
      const parentBlock = blocks[blk.parent_block_idx];
      if (!parentBlock) return null;
      return buildChildrenIndex(parentBlock.row_count || 0, blk.parent_idx || []);
    });

    const childBlocksOf = blocks.map(function () {
      return [];
    });
    const blockByTypeId = new Map();
    const colByFieldId = new Map();
    for (let b = 0; b < blocks.length; b += 1) {
      blockByTypeId.set(blocks[b].type_id, b);
      if (blocks[b].parent_block_idx !== null && blocks[b].parent_block_idx !== undefined) {
        childBlocksOf[blocks[b].parent_block_idx].push(b);
      }
      const cols = blocks[b].columns || [];
      for (let c = 0; c < cols.length; c += 1) {
        colByFieldId.set(cols[c].field_id, { blockIdx: b, colIdx: c });
      }
    }

    function ancestorChain(blockIdx) {
      const chain = [];
      let cur = blockIdx;
      let guard = 0;
      while (cur !== null && cur !== undefined && guard <= blocks.length) {
        chain.push(cur);
        cur = blocks[cur] ? blocks[cur].parent_block_idx : null;
        guard += 1;
      }
      chain.reverse();
      return chain;
    }

    function isAncestorOrSelf(candidateBIdx, baseBIdx) {
      if (candidateBIdx === null || candidateBIdx === undefined || baseBIdx === null || baseBIdx === undefined) {
        return false;
      }
      if (candidateBIdx === baseBIdx) return true;
      let cur = baseBIdx;
      let guard = 0;
      while (cur !== null && cur !== undefined && guard <= blocks.length) {
        if (cur === candidateBIdx) return true;
        cur = blocks[cur] ? blocks[cur].parent_block_idx : null;
        guard += 1;
      }
      return false;
    }

    function resolveAncestorRow(baseBIdx, targetBIdx, baseRowIdx) {
      if (targetBIdx === baseBIdx) return baseRowIdx;
      let curB = baseBIdx;
      let curR = baseRowIdx;
      let guard = 0;
      while (curB !== targetBIdx && guard <= blocks.length) {
        const blk = blocks[curB];
        if (!blk || blk.parent_block_idx === null || blk.parent_block_idx === undefined) return -1;
        const pArr = blk.parent_idx;
        if (!pArr || curR < 0 || curR >= pArr.length) return -1;
        curR = pArr[curR];
        if (curR === null || curR === undefined || curR < 0) return -1;
        curB = blk.parent_block_idx;
        guard += 1;
      }
      return curB === targetBIdx ? curR : -1;
    }

    function normalizeDimSpec(baseBIdx, dimSpecOrColIdx) {
      if (dimSpecOrColIdx === null || dimSpecOrColIdx === undefined) return null;
      if (typeof dimSpecOrColIdx === "number") {
        return { blockIdx: baseBIdx, colIdx: dimSpecOrColIdx };
      }
      if (
        typeof dimSpecOrColIdx === "object" &&
        typeof dimSpecOrColIdx.blockIdx === "number" &&
        typeof dimSpecOrColIdx.colIdx === "number"
      ) {
        if (!isAncestorOrSelf(dimSpecOrColIdx.blockIdx, baseBIdx)) return null;
        return dimSpecOrColIdx;
      }
      return null;
    }

    function getDimColumn(dimSpec) {
      if (!dimSpec) return null;
      return blocks[dimSpec.blockIdx] && blocks[dimSpec.blockIdx].columns[dimSpec.colIdx] || null;
    }

    function readDimRaw(baseBIdx, dimSpecOrColIdx, baseRowIdx) {
      const dim = normalizeDimSpec(baseBIdx, dimSpecOrColIdx);
      if (!dim) return null;
      const targetRow = resolveAncestorRow(baseBIdx, dim.blockIdx, baseRowIdx);
      if (targetRow < 0) return null;
      return getRawCellDisplay(dim.blockIdx, dim.colIdx, targetRow);
    }

    function countDimFormulaErrors(baseBIdx, dimSpecs, activeRows) {
      if (!Array.isArray(dimSpecs) || dimSpecs.length === 0) return 0;
      const byBlk = new Map();
      for (let i = 0; i < dimSpecs.length; i += 1) {
        const d = normalizeDimSpec(baseBIdx, dimSpecs[i]);
        if (!d) continue;
        let list = byBlk.get(d.blockIdx);
        if (!list) {
          list = [];
          byBlk.set(d.blockIdx, list);
        }
        if (!list.includes(d.colIdx)) list.push(d.colIdx);
      }
      let total = 0;
      for (const [dBIdx, colIdxs] of byBlk.entries()) {
        if (dBIdx === baseBIdx) {
          total += countFormulaErrors(baseBIdx, colIdxs, activeRows);
        } else {
          const rows = activeRows || getActiveRows(baseBIdx, null);
          const ancCount = blocks[dBIdx] ? blocks[dBIdx].row_count : 0;
          const seen = new Uint8Array(ancCount);
          const uniqueRows = [];
          for (let i = 0; i < rows.length; i += 1) {
            const ar = resolveAncestorRow(baseBIdx, dBIdx, rows[i]);
            if (ar >= 0 && ar < ancCount && seen[ar] === 0) {
              seen[ar] = 1;
              uniqueRows.push(ar);
            }
          }
          total += countFormulaErrors(dBIdx, colIdxs, uniqueRows);
        }
      }
      return total;
    }

    function getActiveRows(blockIdx, selections, viewerWidgetId, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return new Int32Array(0);
      const rawEntries = listActiveSelections(selections, snapshot.sheet_id || null);
      const ignoreCrossFilters = Boolean(opts && opts.ignoreCrossFilters);
      const entries = ignoreCrossFilters
        ? rawEntries.filter(function (e) { return e.kind === "filter_widget"; })
        : rawEntries;
      const filterBySelectedChildren = Boolean(opts && opts.filterBySelectedChildren);
      const hasHideParentsFilter = entries.some(function (e) {
        return Boolean(e.hideParentsWithoutMatches);
      });

      // Caminho opcional (desligado por padrão): "Filtrar pelos filhos selecionados" ou filtro com
      // "Ocultar pais sem filhos correspondentes" (DEF-13 / §5.1).
      // 1) Aplica todos os filtros diretos de cada bloco com E (mesmo registro filho precisa atender
      //    a todos os filtros sobre aquele bloco filho); autoexclui apenas o próprio emissor em `blockIdx`.
      // 2) Propaga de cima para baixo (top-down) para que filtros de pai restrinjam filhos antes do lift.
      // 3) Propaga de baixo para cima (bottom-up) SOMENTE a partir de subárvores que possuem filtro ativo
      //    com lift habilitado, mantendo cada ancestral com ao menos 1 filho sobrevivente (sem rateio/duplicação).
      // 4) Propaga novamente de cima para baixo (top-down) para que blocos irmãos sigam os ancestrais sobreviventes.
      if ((filterBySelectedChildren || hasHideParentsFilter) && entries.length > 0) {
        const blockCount = blocks.length;
        const masks = new Array(blockCount);
        const constrained = new Uint8Array(blockCount);
        const hasSubtreeFilter = new Uint8Array(blockCount);
        for (let b = 0; b < blockCount; b += 1) {
          const m = new Uint8Array(blocks[b].row_count || 0);
          m.fill(1);
          masks[b] = m;
        }
        let anyApplicable = false;
        for (let e = 0; e < entries.length; e += 1) {
          const entry = entries[e];
          const eb = entry.blockIdx;
          if (eb < 0 || eb >= blockCount) continue;
          if (eb === blockIdx) {
            if (!entry.sourceWidgetId) continue;
            if (viewerWidgetId && entry.sourceWidgetId === viewerWidgetId) continue;
          }
          const rc = blocks[eb].row_count || 0;
          const fMask = new Uint8Array(rc);
          for (let k = 0; k < entry.rows.length; k += 1) {
            const r = entry.rows[k];
            if (r >= 0 && r < rc) fMask[r] = 1;
          }
          const curM = masks[eb];
          for (let r = 0; r < rc; r += 1) {
            if (fMask[r] === 0) curM[r] = 0;
          }
          constrained[eb] = 1;
          if (filterBySelectedChildren || entry.hideParentsWithoutMatches) {
            hasSubtreeFilter[eb] = 1;
          }
          anyApplicable = true;
        }

        if (!anyApplicable) {
          const all = new Int32Array(blk.row_count);
          for (let r = 0; r < blk.row_count; r += 1) all[r] = r;
          return all;
        }

        // Passo 2: top-down (pré-ordem) — não marca hasSubtreeFilter nos filhos sem filtro próprio
        for (let b = 0; b < blockCount; b += 1) {
          const p = blocks[b].parent_block_idx;
          if (p === null || p === undefined || constrained[p] === 0) continue;
          const pIdxArr = blocks[b].parent_idx || [];
          const pMask = masks[p];
          const bMask = masks[b];
          for (let r = 0; r < bMask.length; r += 1) {
            if (bMask[r] === 1) {
              const pr = pIdxArr[r];
              if (pr < 0 || pr >= pMask.length || pMask[pr] === 0) {
                bMask[r] = 0;
              }
            }
          }
          constrained[b] = 1;
        }

        // Passo 3: bottom-up (pós-ordem) — eleva subárvores com filtro ativo para ancestrais
        for (let b = blockCount - 1; b >= 0; b -= 1) {
          if (hasSubtreeFilter[b] === 0) continue;
          const p = blocks[b].parent_block_idx;
          if (p === null || p === undefined) continue;
          const pCount = blocks[p].row_count || 0;
          const parentHasMatch = new Uint8Array(pCount);
          const pIdxArr = blocks[b].parent_idx || [];
          const bMask = masks[b];
          for (let r = 0; r < bMask.length; r += 1) {
            if (bMask[r] === 1) {
              const pr = pIdxArr[r];
              if (pr >= 0 && pr < pCount) parentHasMatch[pr] = 1;
            }
          }
          const pMask = masks[p];
          for (let pr = 0; pr < pCount; pr += 1) {
            if (parentHasMatch[pr] === 0) pMask[pr] = 0;
          }
          hasSubtreeFilter[p] = 1;
          constrained[p] = 1;
        }

        // Passo 4: top-down final — blocos irmãos e descendentes seguem ancestrais sobreviventes
        for (let b = 0; b < blockCount; b += 1) {
          const p = blocks[b].parent_block_idx;
          if (p === null || p === undefined || constrained[p] === 0) continue;
          const pIdxArr = blocks[b].parent_idx || [];
          const pMask = masks[p];
          const bMask = masks[b];
          for (let r = 0; r < bMask.length; r += 1) {
            if (bMask[r] === 1) {
              const pr = pIdxArr[r];
              if (pr < 0 || pr >= pMask.length || pMask[pr] === 0) {
                bMask[r] = 0;
              }
            }
          }
          constrained[b] = 1;
        }

        const targetMask = masks[blockIdx];
        let count = 0;
        for (let r = 0; r < targetMask.length; r += 1) {
          if (targetMask[r] === 1) count += 1;
        }
        const out = new Int32Array(count);
        let pos = 0;
        for (let r = 0; r < targetMask.length; r += 1) {
          if (targetMask[r] === 1) {
            out[pos] = r;
            pos += 1;
          }
        }
        return out;
      }

      const chain = ancestorChain(blockIdx);

      // Coleta todos os filtros aplicáveis a cada bloco na cadeia ancestral -> próprio bloco.
      // No próprio bloco `blockIdx`, aplica todos os filtros de OUTROS emissores (autoexclusão do
      // emissor: `sourceWidgetId === viewerWidgetId` não se autofiltra). Múltiplos emissores no
      // mesmo bloco são combinados com E (interseção).
      const filtersByLevel = chain.map(function (b, idx) {
        const isSelfBlock = idx === chain.length - 1;
        const matched = [];
        for (let e = 0; e < entries.length; e += 1) {
          const entry = entries[e];
          if (entry.blockIdx !== b) continue;
          if (isSelfBlock) {
            // Para seleção no mesmo bloco: exige sourceWidgetId (evita legado numérico sem emissor
            // autofiltrar o próprio bloco) e autoexclui o próprio widget emissor.
            if (!entry.sourceWidgetId) continue;
            if (viewerWidgetId && entry.sourceWidgetId === viewerWidgetId) continue;
          }
          matched.push(entry.rows);
        }
        return matched;
      });

      let firstConstrained = -1;
      for (let i = 0; i < filtersByLevel.length; i += 1) {
        if (filtersByLevel[i].length > 0) {
          firstConstrained = i;
          break;
        }
      }

      if (firstConstrained === -1) {
        const all = new Int32Array(blk.row_count);
        for (let r = 0; r < blk.row_count; r += 1) all[r] = r;
        return all;
      }

      // Interseção E (`AND`) de todas as listas de linhas no nível `firstConstrained`.
      function intersectLevel(levelBlockIdx, baseRows, filterLists) {
        const count = blocks[levelBlockIdx] ? blocks[levelBlockIdx].row_count : 0;
        let cur = baseRows;
        for (let f = 0; f < filterLists.length; f += 1) {
          const fl = filterLists[f];
          if (cur === null) {
            const seen = new Uint8Array(count);
            const dedup = [];
            for (let k = 0; k < fl.length; k += 1) {
              const r = fl[k];
              if (r >= 0 && r < count && seen[r] === 0) {
                seen[r] = 1;
                dedup.push(r);
              }
            }
            cur = Int32Array.from(dedup);
          } else {
            const mask = new Uint8Array(count);
            for (let k = 0; k < fl.length; k += 1) {
              const r = fl[k];
              if (r >= 0 && r < count) mask[r] = 1;
            }
            const next = [];
            for (let k = 0; k < cur.length; k += 1) {
              const r = cur[k];
              if (r >= 0 && r < count && mask[r] === 1) next.push(r);
            }
            cur = Int32Array.from(next);
          }
          if (cur.length === 0) return cur;
        }
        return cur || new Int32Array(0);
      }

      let curRows = intersectLevel(chain[firstConstrained], null, filtersByLevel[firstConstrained]);
      if (curRows.length === 0) return curRows;

      for (let i = firstConstrained + 1; i < chain.length; i += 1) {
        const childBlockIdx = chain[i];
        const csr = childrenIndex[childBlockIdx];
        if (!csr) return new Int32Array(0);
        let total = 0;
        for (let k = 0; k < curRows.length; k += 1) {
          const pRow = curRows[k];
          if (pRow >= 0 && pRow < csr.offsets.length - 1) {
            total += csr.offsets[pRow + 1] - csr.offsets[pRow];
          }
        }
        const nextRows = new Int32Array(total);
        let writePos = 0;
        for (let k = 0; k < curRows.length; k += 1) {
          const pRow = curRows[k];
          if (pRow >= 0 && pRow < csr.offsets.length - 1) {
            const start = csr.offsets[pRow];
            const end = csr.offsets[pRow + 1];
            for (let j = start; j < end; j += 1) {
              nextRows[writePos] = csr.rows[j];
              writePos += 1;
            }
          }
        }
        curRows = nextRows;
        if (filtersByLevel[i].length > 0) {
          curRows = intersectLevel(childBlockIdx, curRows, filtersByLevel[i]);
        }
        if (curRows.length === 0) return curRows;
      }
      return curRows;
    }

    function countFormulaErrors(blockIdx, colIdxs, activeRows) {
      const blk = blocks[blockIdx];
      if (!blk || !Array.isArray(colIdxs) || colIdxs.length === 0) return 0;
      let mask = null;
      if (activeRows !== null && activeRows !== undefined) {
        mask = new Uint8Array(blk.row_count);
        for (let i = 0; i < activeRows.length; i += 1) {
          const r = activeRows[i];
          if (r >= 0 && r < blk.row_count) mask[r] = 1;
        }
      }
      const seenCols = new Set();
      let total = 0;
      for (let i = 0; i < colIdxs.length; i += 1) {
        const ci = colIdxs[i];
        if (ci === null || ci === undefined || seenCols.has(ci)) continue;
        seenCols.add(ci);
        const col = blk.columns[ci];
        if (!col || !Array.isArray(col.errors) || col.errors.length === 0) continue;
        for (let e = 0; e < col.errors.length; e += 1) {
          const errRow = col.errors[e][0];
          if (mask === null || (errRow >= 0 && errRow < mask.length && mask[errRow] === 1)) {
            total += 1;
          }
        }
      }
      return total;
    }

    function getRawCellDisplay(blockIdx, colIdx, rowIdx) {
      const col = blocks[blockIdx] && blocks[blockIdx].columns[colIdx];
      if (!col) return null;
      const v = col.values;
      if (v.enc === "text") {
        const idx = v.indices[rowIdx];
        return idx >= 0 ? stringPool[idx] : null;
      }
      if (v.enc === "number") {
        const m = v.mantissas[rowIdx];
        if (m === null || m === undefined) return null;
        return bigIntToCanonicalDecimal(BigInt(m), v.scale || 0);
      }
      if (v.enc === "date") {
        const d = v.days[rowIdx];
        return d === null || d === undefined ? null : d;
      }
      if (v.enc === "boolean") {
        const f = v.flags[rowIdx];
        if (f === null || f === undefined) return null;
        return f === 1 ? snapshot.bool_true || "true" : snapshot.bool_false || "false";
      }
      return null;
    }

    function getFormattedCell(blockIdx, colIdx, rowIdx) {
      const col = blocks[blockIdx] && blocks[blockIdx].columns[colIdx];
      if (!col) return "—";
      if (col.errors && col.errors.length > 0) {
        // Binary search sparse error list
        let lo = 0;
        let hi = col.errors.length - 1;
        while (lo <= hi) {
          const mid = (lo + hi) >> 1;
          const errRow = col.errors[mid][0];
          if (errRow === rowIdx) return col.errors[mid][1];
          if (errRow < rowIdx) lo = mid + 1;
          else hi = mid - 1;
        }
      }
      const raw = getRawCellDisplay(blockIdx, colIdx, rowIdx);
      if (raw === null || raw === undefined) return "";
      if (col.values.enc === "number") {
        return formatNumberDisplay(raw, col.format, snapshot);
      }
      if (col.values.enc === "date") {
        return formatEpochDays(raw, col.format && col.format.date_style, snapshot.locale);
      }
      return String(raw);
    }

    function getRowLabel(blockIdx, rowIdx) {
      const blk = blocks[blockIdx];
      if (!blk) return "#" + (rowIdx + 1);
      if (blk.columns && blk.columns.length > 0) {
        const v = getFormattedCell(blockIdx, 0, rowIdx);
        if (v) return v;
      }
      return blk.name + " #" + (rowIdx + 1);
    }

    function aggregate(blockIdx, colIdxOrNull, aggKind, activeRows) {
      const rows = activeRows || getActiveRows(blockIdx, null);
      if (colIdxOrNull === null || colIdxOrNull === undefined) {
        if (aggKind === "count") {
          return { kind: "number", canonical: String(rows.length) };
        }
        return null;
      }
      const col = blocks[blockIdx] && blocks[blockIdx].columns[colIdxOrNull];
      if (!col) return null;
      const v = col.values;

      let count = 0;
      let sum = 0n;
      let numCount = 0;
      let minVal = null;
      let maxVal = null;
      const distinct = aggKind === "distinct" ? new Set() : null;

      if (v.enc === "number") {
        const scale = v.scale || 0;
        const mantissas = v.mantissas;
        for (let i = 0; i < rows.length; i += 1) {
          const raw = mantissas[rows[i]];
          if (raw === null || raw === undefined) continue;
          const m = BigInt(raw);
          count += 1;
          numCount += 1;
          sum += m;
          if (minVal === null || m < minVal) minVal = m;
          if (maxVal === null || m > maxVal) maxVal = m;
          if (distinct) distinct.add(m.toString());
        }
        switch (aggKind) {
          case "count":
            return { kind: "number", canonical: String(count), nonNullCount: count };
          case "sum":
            return numCount === 0
              ? null
              : { kind: "number", canonical: bigIntToCanonicalDecimal(sum, scale), nonNullCount: numCount };
          case "avg":
            if (numCount === 0) return null;
            return {
              kind: "number",
              canonical: divideRoundedDecimal(sum, scale, numCount, 12),
              nonNullCount: numCount,
            };
          case "min":
            return minVal === null
              ? null
              : { kind: "number", canonical: bigIntToCanonicalDecimal(minVal, scale), nonNullCount: numCount };
          case "max":
            return maxVal === null
              ? null
              : { kind: "number", canonical: bigIntToCanonicalDecimal(maxVal, scale), nonNullCount: numCount };
          case "distinct":
            return { kind: "number", canonical: String(distinct.size), nonNullCount: count };
          default:
            return null;
        }
      }

      if (v.enc === "text") {
        const indices = v.indices;
        for (let i = 0; i < rows.length; i += 1) {
          const idx = indices[rows[i]];
          if (idx < 0) continue;
          const s = stringPool[idx];
          count += 1;
          const sl = s.toLowerCase();
          if (minVal === null || sl < minVal.lower || (sl === minVal.lower && s < minVal.raw)) {
            minVal = { raw: s, lower: sl };
          }
          if (maxVal === null || sl > maxVal.lower || (sl === maxVal.lower && s > maxVal.raw)) {
            maxVal = { raw: s, lower: sl };
          }
          if (distinct) distinct.add(s);
        }
        switch (aggKind) {
          case "count":
            return { kind: "number", canonical: String(count) };
          case "sum":
            return { kind: "number", canonical: "0" };
          case "avg":
            return null;
          case "min":
            return minVal === null ? null : { kind: "text", canonical: minVal.raw };
          case "max":
            return maxVal === null ? null : { kind: "text", canonical: maxVal.raw };
          case "distinct":
            return { kind: "number", canonical: String(distinct.size) };
          default:
            return null;
        }
      }

      if (v.enc === "date") {
        const days = v.days;
        for (let i = 0; i < rows.length; i += 1) {
          const d = days[rows[i]];
          if (d === null || d === undefined) continue;
          count += 1;
          if (minVal === null || d < minVal) minVal = d;
          if (maxVal === null || d > maxVal) maxVal = d;
          if (distinct) distinct.add(String(d));
        }
        switch (aggKind) {
          case "count":
            return { kind: "number", canonical: String(count) };
          case "sum":
            return { kind: "number", canonical: "0" };
          case "avg":
            return null;
          case "min":
            return minVal === null ? null : { kind: "date", days: minVal };
          case "max":
            return maxVal === null ? null : { kind: "date", days: maxVal };
          case "distinct":
            return { kind: "number", canonical: String(distinct.size) };
          default:
            return null;
        }
      }

      if (v.enc === "boolean") {
        const flags = v.flags;
        for (let i = 0; i < rows.length; i += 1) {
          const f = flags[rows[i]];
          if (f === null || f === undefined) continue;
          count += 1;
          if (minVal === null || f < minVal) minVal = f;
          if (maxVal === null || f > maxVal) maxVal = f;
          if (distinct) distinct.add(f);
        }
        switch (aggKind) {
          case "count":
            return { kind: "number", canonical: String(count) };
          case "sum":
            return { kind: "number", canonical: "0" };
          case "avg":
            return null;
          case "min":
            return minVal === null ? null : { kind: "boolean", value: minVal === 1 };
          case "max":
            return maxVal === null ? null : { kind: "boolean", value: maxVal === 1 };
          case "distinct":
            return { kind: "number", canonical: String(distinct.size) };
          default:
            return null;
        }
      }

      return null;
    }

    function formatAggValue(aggRes, col, aggKind) {
      if (!aggRes) return "—";
      if (aggKind === "count" || aggKind === "distinct") {
        return formatNumberDisplay(aggRes.canonical, { style: "integer" }, snapshot);
      }
      if (aggRes.kind === "number") {
        return formatNumberDisplay(aggRes.canonical, col && col.format, snapshot);
      }
      if (aggRes.kind === "date") {
        return formatEpochDays(aggRes.days, col && col.format && col.format.date_style, snapshot.locale);
      }
      if (aggRes.kind === "boolean") {
        return aggRes.value ? snapshot.bool_true || "true" : snapshot.bool_false || "false";
      }
      return String(aggRes.canonical || "—");
    }

    function getActiveMask(blockIdx, selections, viewerWidgetId, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return new Uint8Array(0);
      const mask = new Uint8Array(blk.row_count);
      const active = getActiveRows(blockIdx, selections, viewerWidgetId, opts);
      for (let i = 0; i < active.length; i += 1) {
        mask[active[i]] = 1;
      }
      return mask;
    }

    function groupByCategory(blockIdx, catDimSpec, valColIdxOrNull, aggKind, activeRows, opts) {
      const rows = activeRows || getActiveRows(blockIdx, null);
      const options = opts || {};
      const maxBars = options.maxBars || 20;
      const groupOthers = options.groupOthers !== false;
      const sortMode = options.sort || "value_desc";
      const emptyLabel = options.emptyLabel || "(Vazio)";
      const othersLabel = options.othersLabel || "Outros";
      const catDim = normalizeDimSpec(blockIdx, catDimSpec);
      const catCol = getDimColumn(catDim);
      const valCol =
        valColIdxOrNull !== null && valColIdxOrNull !== undefined && blocks[blockIdx]
          ? blocks[blockIdx].columns[valColIdxOrNull]
          : null;

      const buckets = new Map();
      // Caminho rápido sem alocação de strings por linha quando a coluna usa `string_pool` no mesmo bloco.
      if (
        catDim &&
        catDim.blockIdx === blockIdx &&
        catCol &&
        catCol.values &&
        catCol.values.enc === "text" &&
        Array.isArray(catCol.values.pool_idx)
      ) {
        const poolIdxArr = catCol.values.pool_idx;
        const byPoolId = new Map();
        for (let i = 0; i < rows.length; i += 1) {
          const r = rows[i];
          const pid = poolIdxArr[r];
          const key = pid === null || pid === undefined ? -1 : pid;
          let list = byPoolId.get(key);
          if (!list) {
            list = [];
            byPoolId.set(key, list);
          }
          list.push(r);
        }
        for (const [pid, bucketRows] of byPoolId.entries()) {
          const raw = pid < 0 ? null : stringPool[pid];
          const label = raw === null || raw === undefined || raw === "" ? emptyLabel : String(raw);
          let existing = buckets.get(label);
          if (existing) {
            for (let j = 0; j < bucketRows.length; j += 1) existing.push(bucketRows[j]);
          } else {
            buckets.set(label, bucketRows);
          }
        }
      } else {
        for (let i = 0; i < rows.length; i += 1) {
          const r = rows[i];
          let rawCat = catDim ? readDimRaw(blockIdx, catDim, r) : null;
          if (rawCat !== null && catCol && catCol.values.enc === "date") {
            rawCat = formatEpochDays(rawCat, catCol.format && catCol.format.date_style, snapshot.locale);
          }
          const label = rawCat === null || rawCat === "" ? emptyLabel : String(rawCat);
          let list = buckets.get(label);
          if (!list) {
            list = [];
            buckets.set(label, list);
          }
          list.push(r);
        }
      }

      const items = [];
      for (const [label, bucketRows] of buckets.entries()) {
        const agg = aggregate(blockIdx, valColIdxOrNull, aggKind, bucketRows);
        const num = agg && agg.canonical !== undefined ? Number(agg.canonical) : 0;
        items.push({
          label,
          canonical: agg && agg.canonical !== undefined ? agg.canonical : "0",
          numericValue: Number.isFinite(num) ? num : 0,
          formatted: formatAggValue(agg, valCol, aggKind),
          rowCount: bucketRows.length,
          rows: bucketRows,
        });
      }

      items.sort(function (a, b) {
        if (sortMode === "value_asc") return a.numericValue - b.numericValue || a.label.localeCompare(b.label);
        if (sortMode === "label_asc") return a.label.localeCompare(b.label);
        if (sortMode === "label_desc") return b.label.localeCompare(a.label);
        return b.numericValue - a.numericValue || a.label.localeCompare(b.label);
      });

      if (items.length > maxBars && maxBars > 0) {
        const head = items.slice(0, groupOthers ? Math.max(1, maxBars - 1) : maxBars);
        if (groupOthers) {
          const tailRows = [];
          for (let i = head.length; i < items.length; i += 1) {
            for (let j = 0; j < items[i].rows.length; j += 1) {
              tailRows.push(items[i].rows[j]);
            }
          }
          const tailAgg = aggregate(blockIdx, valColIdxOrNull, aggKind, tailRows);
          const tailNum = tailAgg && tailAgg.canonical !== undefined ? Number(tailAgg.canonical) : 0;
          head.push({
            label: othersLabel,
            canonical: tailAgg && tailAgg.canonical !== undefined ? tailAgg.canonical : "0",
            numericValue: Number.isFinite(tailNum) ? tailNum : 0,
            formatted: formatAggValue(tailAgg, valCol, aggKind),
            rowCount: tailRows.length,
            rows: tailRows,
            isOthers: true,
          });
        }
        return head;
      }
      return items;
    }

    function computeGanttItems(blockIdx, cfg, activeRows) {
      const rows = activeRows || getActiveRows(blockIdx, null);
      const blk = blocks[blockIdx];
      if (!blk) return { scale: null, items: [] };
      const startCol = blk.columns[cfg.startColIdx];
      const endCol = blk.columns[cfg.endColIdx];
      const taskCol =
        cfg.taskColIdx !== null && cfg.taskColIdx !== undefined ? blk.columns[cfg.taskColIdx] : null;
      const progCol =
        cfg.progressColIdx !== null && cfg.progressColIdx !== undefined
          ? blk.columns[cfg.progressColIdx]
          : null;
      if (!startCol || !endCol) return { scale: null, items: [] };

      function readCoord(col, rowIdx) {
        const v = col.values;
        if (v.enc === "date") {
          const d = v.days[rowIdx];
          return typeof d === "number" && Number.isFinite(d) ? d : null;
        }
        if (v.enc === "number") {
          const m = v.mantissas[rowIdx];
          if (m === null || m === undefined) return null;
          const n = Number(bigIntToCanonicalDecimal(BigInt(m), v.scale || 0));
          return Number.isFinite(n) ? n : null;
        }
        return null;
      }

      function readProgress(col, rowIdx) {
        if (!col) return 0;
        const v = col.values;
        if (v.enc === "number") {
          const m = v.mantissas[rowIdx];
          if (m === null || m === undefined) return 0;
          const n = Number(bigIntToCanonicalDecimal(BigInt(m), v.scale || 0));
          if (!Number.isFinite(n)) return 0;
          const ratio = col.format && col.format.is_percent ? n : n / 100.0;
          return Math.max(0, Math.min(1, ratio));
        }
        return 0;
      }

      let minVal = Infinity;
      let maxVal = -Infinity;
      const rawPairs = new Array(rows.length);
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const s = readCoord(startCol, r);
        const e = readCoord(endCol, r);
        rawPairs[i] = [r, s, e];
        if (s !== null && e !== null) {
          if (s < minVal) minVal = s;
          if (e < minVal) minVal = e;
          if (s > maxVal) maxVal = s;
          if (e > maxVal) maxVal = e;
        }
      }
      if (!Number.isFinite(minVal) || !Number.isFinite(maxVal)) {
        return { scale: null, items: [] };
      }

      const span = Math.max(0, maxVal - minVal);
      const mapX = function (x) {
        if (span <= 1e-12) return 0;
        return Math.max(0, Math.min(1, (x - minVal) / span));
      };

      const items = [];
      for (let i = 0; i < rawPairs.length; i += 1) {
        const [r, s, e] = rawPairs[i];
        const label = taskCol ? getFormattedCell(blockIdx, cfg.taskColIdx, r) || "" : "#" + (r + 1);
        if (s === null || e === null) {
          items.push({ rowIdx: r, label, state: "missing" });
        } else if (e < s) {
          items.push({
            rowIdx: r,
            label,
            state: "invalid_order",
            start: s,
            end: e,
            startRatio: mapX(e),
            endRatio: mapX(s),
          });
        } else {
          const progress = readProgress(progCol, r);
          items.push({
            rowIdx: r,
            label,
            state: "normal",
            start: s,
            end: e,
            startRatio: span <= 1e-12 ? 0 : mapX(s),
            endRatio: span <= 1e-12 ? 0 : mapX(e),
            progressRatio: progress,
            isZero: progress <= 1e-4,
          });
        }
      }
      return { scale: { minVal, maxVal, span }, items };
    }

    function rowsForCategory(blockIdx, catDimSpec, targetLabel, isOthers, headLabelsSet, emptyLabel) {
      const blk = blocks[blockIdx];
      if (!blk) return [];
      const catDim = normalizeDimSpec(blockIdx, catDimSpec);
      const catCol = getDimColumn(catDim);
      if (!catCol) return [];
      const emptyLbl = emptyLabel || "(Vazio)";
      const out = [];
      const count = blk.row_count || 0;
      for (let r = 0; r < count; r += 1) {
        let rawCat = readDimRaw(blockIdx, catDim, r);
        if (rawCat !== null && catCol.values && catCol.values.enc === "date") {
          rawCat = formatEpochDays(rawCat, catCol.format && catCol.format.date_style, snapshot.locale);
        }
        const label = rawCat === null || rawCat === "" ? emptyLbl : String(rawCat);
        if (isOthers) {
          if (!headLabelsSet || !headLabelsSet.has(label)) out.push(r);
        } else if (label === targetLabel) {
          out.push(r);
        }
      }
      return out;
    }

    function readBucketInfo(blockIdx, dimSpecOrColIdx, rowIdx, dateGranularity, emptyLabel) {
      const dim = normalizeDimSpec(blockIdx, dimSpecOrColIdx);
      const col = getDimColumn(dim);
      if (!col) return { key: emptyLabel, label: emptyLabel, isDateBucket: false };
      const raw = readDimRaw(blockIdx, dim, rowIdx);
      if (raw === null || raw === undefined || raw === "") {
        return { key: "\uffff_empty", label: emptyLabel, isDateBucket: false };
      }
      if (col.values && col.values.enc === "date") {
        const gran = dateGranularity && dateGranularity !== "none" ? dateGranularity : "day";
        const k = dateBucketKey(raw, gran);
        if (!k) return { key: "\uffff_empty", label: emptyLabel, isDateBucket: false };
        return {
          key: k,
          label: formatDateBucketLabel(k, gran, snapshot.locale),
          isDateBucket: true,
        };
      }
      const s = String(raw);
      return { key: s, label: s, isDateBucket: false };
    }

    function rowsForCategoryBucket(blockIdx, catDimSpec, targetKey, dateGranularity, emptyLabel, seriesDimSpec, targetSeriesLabel) {
      const blk = blocks[blockIdx];
      if (!blk) return [];
      const out = [];
      const count = blk.row_count || 0;
      const emp = emptyLabel || "(Vazio)";
      for (let r = 0; r < count; r += 1) {
        const info = readBucketInfo(blockIdx, catDimSpec, r, dateGranularity, emp);
        if (info.key !== targetKey) continue;
        if (seriesDimSpec !== null && seriesDimSpec !== undefined && targetSeriesLabel !== null && targetSeriesLabel !== undefined) {
          const sInfo = readBucketInfo(blockIdx, seriesDimSpec, r, "none", emp);
          if (sInfo.label !== targetSeriesLabel) continue;
        }
        out.push(r);
      }
      return out;
    }

    function addCanonicalDecimals(aStr, bStr) {
      function parseParts(str) {
        const s = String(str || "0").trim();
        const neg = s.startsWith("-");
        const clean = neg ? s.slice(1) : s;
        const p = clean.split(".");
        const intP = p[0] || "0";
        const fracP = p[1] || "";
        const m = BigInt((intP + fracP).replace(/^0+(?=\d)/, "") || "0");
        return { m: neg ? -m : m, scale: fracP.length };
      }
      const pa = parseParts(aStr);
      const pb = parseParts(bStr);
      const sc = Math.max(pa.scale, pb.scale);
      const ma = pa.m * pow10BigInt(sc - pa.scale);
      const mb = pb.m * pow10BigInt(sc - pb.scale);
      return bigIntToCanonicalDecimal(ma + mb, sc);
    }

    /**
     * Motor analítico cartesiano compartilhado (D29, D30, D31 Pareto/Curva S).
     * Calcula séries exatas em ponto fixo BigInt para presets:
     * line | area | bar_grouped | bar_stacked | bar_stacked_100 | combo | pareto | s_curve.
     */
    function buildCartesianData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const catDim = normalizeDimSpec(blockIdx, opts.catDim !== undefined ? opts.catDim : opts.catColIdx);
      const catCol = getDimColumn(catDim);
      if (!catCol) return null;
      const preset = opts.preset || "line";
      const isDateCat = Boolean(catCol.values && catCol.values.enc === "date");
      const gran = isDateCat
        ? (opts.dateGranularity && opts.dateGranularity !== "none" ? opts.dateGranularity : "month")
        : "none";
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const othersLabel = opts.othersLabel || "Outros";
      const maxCats = opts.maxCategories || 20;
      const groupOthers = opts.groupOthers !== false;
      const seriesDim = normalizeDimSpec(
        blockIdx,
        opts.seriesDim !== undefined ? opts.seriesDim : opts.seriesColIdx
      );
      const measures = Array.isArray(opts.measures) && opts.measures.length > 0
        ? opts.measures
        : [{ colIdx: null, agg: "count", chartType: preset === "line" || preset === "area" ? "line" : "bar", yAxis: 0, name: blk.name }];

      // 1. Agrupa linhas por categoria (e opcionalmente por série)
      const bucketOrder = new Map(); // key -> { key, label, rows, bySeries: Map<sLabel, row[]> }
      const seriesLabelsSet = new Set();
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const bInfo = readBucketInfo(blockIdx, catDim, r, gran, emptyLabel);
        let bObj = bucketOrder.get(bInfo.key);
        if (!bObj) {
          bObj = { key: bInfo.key, label: bInfo.label, rows: [], bySeries: new Map() };
          bucketOrder.set(bInfo.key, bObj);
        }
        bObj.rows.push(r);
        if (seriesDim !== null) {
          const sInfo = readBucketInfo(blockIdx, seriesDim, r, "none", emptyLabel);
          seriesLabelsSet.add(sInfo.label);
          let sList = bObj.bySeries.get(sInfo.label);
          if (!sList) {
            sList = [];
            bObj.bySeries.set(sInfo.label, sList);
          }
          sList.push(r);
        }
      }

      let buckets = Array.from(bucketOrder.values());
      if (buckets.length === 0) {
        return { categories: [], series: [], warnings: [], isDateCat, gran };
      }

      // 2. Ordenação (cronológica para datas / Curva S; decrescente para Pareto; configurável para demais)
      const sortMode = opts.sort || "auto";
      const primaryMeasure = measures[0];
      const bucketTotals = new Map();
      for (const b of buckets) {
        const agg = aggregate(blockIdx, primaryMeasure.colIdx, primaryMeasure.agg, b.rows);
        const num = agg && agg.canonical !== undefined ? Number(agg.canonical) : 0;
        bucketTotals.set(b.key, {
          canonical: agg && agg.canonical !== undefined ? agg.canonical : "0",
          num: Number.isFinite(num) ? num : 0,
        });
      }

      if (preset === "s_curve" || (sortMode === "auto" && isDateCat && preset !== "pareto") || sortMode === "label_asc") {
        buckets.sort(function (a, b) { return a.key.localeCompare(b.key); });
      } else if (sortMode === "label_desc") {
        buckets.sort(function (a, b) { return b.key.localeCompare(a.key); });
      } else if (sortMode === "value_asc" && preset !== "pareto") {
        buckets.sort(function (a, b) {
          return (bucketTotals.get(a.key).num - bucketTotals.get(b.key).num) || a.label.localeCompare(b.label);
        });
      } else {
        // value_desc ou auto não-data ou pareto
        buckets.sort(function (a, b) {
          return (bucketTotals.get(b.key).num - bucketTotals.get(a.key).num) || a.label.localeCompare(b.label);
        });
      }

      const warnings = [];

      // Guarda de negativos no Pareto (§5.3)
      if (preset === "pareto") {
        let omittedNeg = 0;
        buckets = buckets.filter(function (b) {
          const v = bucketTotals.get(b.key).num;
          if (v < 0) {
            omittedNeg += 1;
            return false;
          }
          return true;
        });
        if (omittedNeg > 0) {
          warnings.push({ kind: "neg_pareto", count: omittedNeg });
        }
      }

      // Top-N + Outros para não-temporais (ou quando exceder maxCats)
      if (!isDateCat && maxCats > 0 && buckets.length > maxCats) {
        const keepN = groupOthers ? Math.max(1, maxCats - 1) : maxCats;
        const head = buckets.slice(0, keepN);
        if (groupOthers) {
          const tailRows = [];
          const tailBySeries = new Map();
          for (let i = keepN; i < buckets.length; i += 1) {
            for (const r of buckets[i].rows) tailRows.push(r);
            for (const [sl, sRows] of buckets[i].bySeries.entries()) {
              let acc = tailBySeries.get(sl);
              if (!acc) { acc = []; tailBySeries.set(sl, acc); }
              for (const r of sRows) acc.push(r);
            }
          }
          head.push({
            key: "\ufffe_others",
            label: othersLabel,
            rows: tailRows,
            bySeries: tailBySeries,
            isOthers: true,
          });
        }
        buckets = head;
      }

      // 3. Monta séries (quebra por campo `series` OU múltiplas medidas `measures`)
      const outSeries = [];
      if (seriesDim !== null && preset !== "pareto" && preset !== "s_curve") {
        const sortedSeriesNames = Array.from(seriesLabelsSet).sort();
        const m0 = measures[0];
        const valCol = m0.colIdx !== null && m0.colIdx !== undefined ? blk.columns[m0.colIdx] : null;
        for (let si = 0; si < sortedSeriesNames.length; si += 1) {
          const sName = sortedSeriesNames[si];
          const values = [];
          const canonicals = [];
          for (const b of buckets) {
            const sRows = b.bySeries.get(sName) || [];
            if (sRows.length === 0) {
              values.push(opts.missingDatePolicy === "zero" ? 0 : null);
              canonicals.push(opts.missingDatePolicy === "zero" ? "0" : null);
            } else {
              const agg = aggregate(blockIdx, m0.colIdx, m0.agg, sRows);
              const canon = agg && agg.canonical !== undefined ? agg.canonical : null;
              canonicals.push(canon);
              values.push(canon !== null ? Number(canon) : null);
            }
          }
          outSeries.push({
            name: sName,
            seriesLabelFilter: sName,
            chartType: preset === "line" || preset === "area" ? "line" : "bar",
            isArea: preset === "area",
            yAxisIndex: 0,
            stack: preset === "bar_stacked" || preset === "bar_stacked_100" ? "total" : null,
            col: valCol,
            agg: m0.agg,
            values,
            canonicals,
            colorIndex: si,
          });
        }
      } else if (preset === "pareto") {
        const m0 = measures[0];
        const valCol = m0.colIdx !== null && m0.colIdx !== undefined ? blk.columns[m0.colIdx] : null;
        const barVals = [];
        const barCanons = [];
        let grandTotal = 0;
        for (const b of buckets) {
          const agg = aggregate(blockIdx, m0.colIdx, m0.agg, b.rows);
          const canon = agg && agg.canonical !== undefined ? agg.canonical : "0";
          const n = Number(canon);
          const v = Number.isFinite(n) && n > 0 ? n : 0;
          barCanons.push(canon);
          barVals.push(v);
          grandTotal += v;
        }
        let running = 0;
        const cumPct = barVals.map(function (v) {
          running += v;
          return grandTotal > 0 ? Math.round((running / grandTotal) * 10000) / 100 : 0;
        });
        outSeries.push({
          name: m0.name || (valCol ? valCol.name : blk.name),
          chartType: "bar",
          yAxisIndex: 0,
          col: valCol,
          agg: m0.agg,
          values: barVals,
          canonicals: barCanons,
          colorIndex: 0,
        });
        outSeries.push({
          name: opts.paretoCumLabel || "% Acumulado",
          chartType: "line",
          yAxisIndex: 1,
          isPercentAxis: true,
          col: null,
          agg: "pct",
          values: cumPct,
          canonicals: cumPct.map(function (p) { return p.toFixed(1) + "%"; }),
          colorIndex: 1,
          markLine80: true,
        });
      } else if (preset === "s_curve") {
        const cutoffActual = opts.sCurveCutoffActual !== false;
        const explicitCutoff = opts.actualCutoff ? String(opts.actualCutoff).trim() : "";
        for (let mi = 0; mi < measures.length; mi += 1) {
          const m = measures[mi];
          const valCol = m.colIdx !== null && m.colIdx !== undefined ? blk.columns[m.colIdx] : null;
          const isActual = mi >= 1;
          // Identifica último período com dado não-nulo para data de corte do Realizado
          let lastDataIdx = buckets.length - 1;
          if (isActual && cutoffActual) {
            lastDataIdx = -1;
            for (let bi = 0; bi < buckets.length; bi += 1) {
              if (explicitCutoff && buckets[bi].key > explicitCutoff) continue;
              const agg = aggregate(blockIdx, m.colIdx, m.agg, buckets[bi].rows);
              const hasRealData = agg && (
                agg.nonNullCount !== undefined
                  ? agg.nonNullCount > 0
                  : (m.agg === "count" ? buckets[bi].rows.length > 0 : agg.canonical !== null)
              );
              if (hasRealData && agg.canonical !== undefined && agg.canonical !== null) {
                lastDataIdx = bi;
              }
            }
          }
          let accCanon = "0";
          const vals = [];
          const canons = [];
          for (let bi = 0; bi < buckets.length; bi += 1) {
            if (isActual && cutoffActual && (bi > lastDataIdx || (explicitCutoff && buckets[bi].key > explicitCutoff))) {
              vals.push(null);
              canons.push(null);
              continue;
            }
            const agg = aggregate(blockIdx, m.colIdx, m.agg, buckets[bi].rows);
            const delta = agg && agg.canonical !== undefined ? agg.canonical : "0";
            accCanon = addCanonicalDecimals(accCanon, delta);
            canons.push(accCanon);
            vals.push(Number(accCanon));
          }
          outSeries.push({
            name: m.name || (valCol ? valCol.name : (mi === 0 ? (opts.plannedLabel || "Previsto") : (opts.actualLabel || "Realizado"))),
            chartType: "line",
            yAxisIndex: 0,
            dashed: mi === 0,
            col: valCol,
            agg: m.agg,
            values: vals,
            canonicals: canons,
            colorIndex: mi,
          });
        }
      } else {
        // 1 ou mais medidas (line, area, bar_grouped, bar_stacked, bar_stacked_100, combo)
        for (let mi = 0; mi < measures.length; mi += 1) {
          const m = measures[mi];
          const valCol = m.colIdx !== null && m.colIdx !== undefined ? blk.columns[m.colIdx] : null;
          const vals = [];
          const canons = [];
          let lastNonNull = null;
          let lastNonNullCanon = null;
          for (const b of buckets) {
            const agg = aggregate(blockIdx, m.colIdx, m.agg, b.rows);
            let canon = agg && agg.canonical !== undefined ? agg.canonical : null;
            let num = canon !== null ? Number(canon) : null;
            if (num === null) {
              if (opts.missingDatePolicy === "zero") {
                num = 0;
                canon = "0";
              } else if (opts.missingDatePolicy === "carry_forward" && lastNonNull !== null) {
                num = lastNonNull;
                canon = lastNonNullCanon;
              }
            } else {
              lastNonNull = num;
              lastNonNullCanon = canon;
            }
            vals.push(num);
            canons.push(canon);
          }
          const cType = preset === "combo"
            ? (m.chartType || (mi === 0 ? "bar" : "line"))
            : (preset === "line" || preset === "area" ? "line" : "bar");
          outSeries.push({
            name: m.name || (valCol ? valCol.name : blk.name),
            chartType: cType,
            isArea: preset === "area" || m.chartType === "area",
            yAxisIndex: preset === "combo" ? (m.yAxis || (mi >= 1 ? 1 : 0)) : 0,
            stack: preset === "bar_stacked" || preset === "bar_stacked_100" ? "total" : null,
            col: valCol,
            agg: m.agg,
            values: vals,
            canonicals: canons,
            colorIndex: mi,
          });
        }
      }

      // 4. Normalização 100% empilhado (D30 / §5.3)
      if (preset === "bar_stacked_100" && outSeries.length > 0) {
        let hasNeg = false;
        for (let bi = 0; bi < buckets.length; bi += 1) {
          let sumAbs = 0;
          for (const s of outSeries) {
            const v = s.values[bi];
            if (v !== null && v !== undefined) {
              if (v < 0) hasNeg = true;
              sumAbs += Math.abs(v);
            }
          }
          for (const s of outSeries) {
            const v = s.values[bi];
            if (v === null || v === undefined || sumAbs === 0) {
              s.values[bi] = 0;
              s.canonicals[bi] = "0%";
            } else {
              const pct = Math.round((v / sumAbs) * 1000) / 10;
              s.values[bi] = pct;
              s.canonicals[bi] = pct.toFixed(1) + "%";
            }
          }
        }
        if (hasNeg) warnings.push({ kind: "neg_stacked_100" });
      }

      return {
        categories: buckets.map(function (b) { return { key: b.key, label: b.label, rows: b.rows, isOthers: Boolean(b.isOthers) }; }),
        series: outSeries,
        warnings,
        isDateCat,
        gran,
      };
    }

    function buildPieData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const catDim = opts.catDim !== undefined ? opts.catDim : opts.catColIdx;
      const valColIdx = opts.valColIdx !== undefined ? opts.valColIdx : null;
      const aggKind = opts.agg || (valColIdx !== null ? "sum" : "count");
      const maxSlices = Math.max(1, opts.maxSlices || 6);
      const groupOthers = opts.groupOthers !== false;
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const othersLabel = opts.othersLabel || "Outros";
      const all = groupByCategory(blockIdx, catDim, valColIdx, aggKind, rows, {
        maxBars: 100000,
        groupOthers: false,
        sort: "value_desc",
        emptyLabel,
        othersLabel,
      });
      const warnings = [];
      let omittedNonPos = 0;
      const pos = [];
      for (const it of all) {
        if (!Number.isFinite(it.numericValue) || it.numericValue <= 0) {
          omittedNonPos += 1;
        } else {
          pos.push(it);
        }
      }
      if (omittedNonPos > 0) warnings.push({ kind: "neg_pie", count: omittedNonPos });
      let slices = pos;
      if (pos.length > maxSlices) {
        const keep = groupOthers ? Math.max(1, maxSlices - 1) : maxSlices;
        const head = pos.slice(0, keep);
        if (groupOthers) {
          const tailRows = [];
          for (let i = keep; i < pos.length; i += 1) {
            for (const r of pos[i].rows) tailRows.push(r);
          }
          const agg = aggregate(blockIdx, valColIdx, aggKind, tailRows);
          const canon = agg && agg.canonical !== undefined ? agg.canonical : "0";
          const valCol = valColIdx !== null ? blk.columns[valColIdx] : null;
          head.push({
            label: othersLabel,
            rows: tailRows,
            canonical: canon,
            numericValue: Number(canon) || 0,
            formatted: formatAggValue(agg, valCol, aggKind),
            isOthers: true,
          });
        }
        slices = head;
      }
      const total = slices.reduce(function (acc, s) { return acc + s.numericValue; }, 0);
      return { slices, total, warnings };
    }

    function buildWaterfallData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const catDim = opts.catDim !== undefined ? opts.catDim : opts.catColIdx;
      const valColIdx = opts.valColIdx;
      const aggKind = opts.agg || "sum";
      const items = groupByCategory(blockIdx, catDim, valColIdx, aggKind, rows, {
        maxBars: opts.maxCategories || 20,
        groupOthers: opts.groupOthers !== false,
        sort: opts.sort || "label_asc",
        emptyLabel: opts.emptyLabel || "(Vazio)",
        othersLabel: opts.othersLabel || "Outros",
      });
      const rawSubs = opts.subtotalCategories;
      const subtotalSet = new Set();
      if (Array.isArray(rawSubs)) {
        for (const s of rawSubs) {
          const k = String(s || "").trim().toLowerCase();
          if (k) subtotalSet.add(k);
        }
      } else if (typeof rawSubs === "string" && rawSubs.trim()) {
        for (const s of rawSubs.split(",")) {
          const k = s.trim().toLowerCase();
          if (k) subtotalSet.add(k);
        }
      }
      const valCol = valColIdx !== null ? blk.columns[valColIdx] : null;
      let running = 0;
      const steps = [];
      for (const it of items) {
        const lblLower = String(it.label || "").trim().toLowerCase();
        const isSubtotal =
          !it.isOthers && (subtotalSet.has(lblLower) || lblLower.startsWith("subtotal"));
        if (isSubtotal) {
          const subCanon = String(Math.round(running * 1e6) / 1e6);
          steps.push({
            label: it.label,
            rows: it.rows,
            isOthers: false,
            delta: running,
            base: running < 0 ? running : 0,
            height: Math.abs(running),
            start: 0,
            end: running,
            canonical: subCanon,
            formatted: formatNumberDisplay(subCanon, valCol ? valCol.format : null, snapshot),
            isTotal: false,
            isSubtotal: true,
          });
          continue;
        }
        const delta = Number.isFinite(it.numericValue) ? it.numericValue : 0;
        const start = running;
        const end = running + delta;
        const base = Math.min(start, end);
        const height = Math.abs(delta);
        steps.push({
          label: it.label,
          rows: it.rows,
          isOthers: Boolean(it.isOthers),
          delta,
          base,
          height,
          start,
          end,
          canonical: it.canonical,
          formatted: it.formatted,
          isTotal: false,
          isSubtotal: false,
        });
        running = end;
      }
      const totalValue = running;
      if (opts.showTotal !== false && steps.length > 0) {
        const totCanon = String(Math.round(totalValue * 1e6) / 1e6);
        steps.push({
          label: opts.totalLabel || "Total",
          rows: [],
          isOthers: false,
          delta: totalValue,
          base: totalValue < 0 ? totalValue : 0,
          height: Math.abs(totalValue),
          start: 0,
          end: totalValue,
          canonical: totCanon,
          formatted: formatNumberDisplay(totCanon, valCol ? valCol.format : null, snapshot),
          isTotal: true,
          isSubtotal: false,
        });
      }
      const connectors = [];
      for (let i = 0; i < steps.length - 1; i += 1) {
        connectors.push({ fromIdx: i, toIdx: i + 1, value: steps[i].end });
      }
      return { steps, totalValue, connectors };
    }

    function buildScatterData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const xColIdx = opts.xColIdx;
      const yColIdx = opts.yColIdx;
      const sizeColIdx = opts.sizeColIdx !== undefined ? opts.sizeColIdx : null;
      const colorDim = normalizeDimSpec(
        blockIdx,
        opts.colorDim !== undefined ? opts.colorDim : opts.colorColIdx
      );
      const useAbsSize = Boolean(opts.useAbsSize);
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const groups = new Map();
      let omittedNeg = 0;
      let absNegCount = 0;
      let minSize = Infinity;
      let maxSize = -Infinity;
      let totalPts = 0;

      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const rx = getRawCellDisplay(blockIdx, xColIdx, r);
        const ry = getRawCellDisplay(blockIdx, yColIdx, r);
        if (rx === null || rx === undefined || rx === "" || ry === null || ry === undefined || ry === "") continue;
        const x = Number(rx);
        const y = Number(ry);
        if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
        let sz = null;
        let isNegBubble = false;
        if (sizeColIdx !== null) {
          const rs = getRawCellDisplay(blockIdx, sizeColIdx, r);
          const sn = rs !== null && rs !== undefined && rs !== "" ? Number(rs) : NaN;
          if (!Number.isFinite(sn)) continue;
          if (sn <= 0) {
            if (useAbsSize && sn < 0) {
              sz = Math.abs(sn);
              isNegBubble = true;
              absNegCount += 1;
            } else {
              omittedNeg += 1;
              continue;
            }
          } else {
            sz = sn;
          }
          if (sz < minSize) minSize = sz;
          if (sz > maxSize) maxSize = sz;
        }
        let grpName = blk.name;
        if (colorDim !== null) {
          const rc = readDimRaw(blockIdx, colorDim, r);
          grpName = rc === null || rc === undefined || rc === "" ? emptyLabel : String(rc);
        }
        let arr = groups.get(grpName);
        if (!arr) {
          arr = [];
          groups.set(grpName, arr);
        }
        arr.push({
          rowIdx: r,
          x,
          y,
          size: sz,
          isNegBubble,
          label: getRowLabel(blockIdx, r),
        });
        totalPts += 1;
      }
      const warnings = [];
      if (omittedNeg > 0) warnings.push({ kind: "neg_bubble", count: omittedNeg });
      if (absNegCount > 0) warnings.push({ kind: "neg_bubble_abs", count: absNegCount });
      const series = Array.from(groups.entries()).map(function (pair) {
        return { name: pair[0], points: pair[1] };
      });
      return {
        series,
        totalPts,
        minSize: Number.isFinite(minSize) ? minSize : 1,
        maxSize: Number.isFinite(maxSize) ? maxSize : 1,
        hasSize: sizeColIdx !== null,
        warnings,
      };
    }

    function buildPivotData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const rawRowDims = Array.isArray(opts.rowDimSpecs)
        ? opts.rowDimSpecs
        : Array.isArray(opts.rowDimCols)
          ? opts.rowDimCols
          : [];
      const rowDimSpecs = rawRowDims
        .map(function (d) { return normalizeDimSpec(blockIdx, d); })
        .filter(Boolean);
      const colDimSpec = normalizeDimSpec(
        blockIdx,
        opts.colDimSpec !== undefined ? opts.colDimSpec : opts.colDimCol
      );
      const measures = Array.isArray(opts.measures) && opts.measures.length > 0
        ? opts.measures
        : [{ colIdx: null, agg: "count", name: blk.name }];
      const maxCols = Math.max(1, opts.maxCols || 40);
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const otherColsLabel = opts.otherColsLabel || "Outras colunas";
      const grandTotalLabel = opts.grandTotalLabel || "Total geral";

      function readDimLabel(dimSpec, r) {
        const col = getDimColumn(dimSpec);
        if (!col) return emptyLabel;
        const raw = readDimRaw(blockIdx, dimSpec, r);
        if (raw === null || raw === undefined || raw === "") return emptyLabel;
        if (col.values && col.values.enc === "date") {
          return formatEpochDays(raw, col.format && col.format.date_style, snapshot.locale);
        }
        return String(raw);
      }

      // 1. Descobre colunas distintas (cap maxCols + "Outras colunas")
      let colKeys = [];
      let colOthersSet = null;
      if (colDimSpec !== null) {
        const colCounts = new Map();
        for (let i = 0; i < rows.length; i += 1) {
          const lbl = readDimLabel(colDimSpec, rows[i]);
          colCounts.set(lbl, (colCounts.get(lbl) || 0) + 1);
        }
        const sortedCols = Array.from(colCounts.entries()).sort(function (a, b) {
          return b[1] - a[1] || a[0].localeCompare(b[0]);
        });
        if (sortedCols.length > maxCols) {
          const head = sortedCols.slice(0, Math.max(1, maxCols - 1)).map(function (x) { return x[0]; });
          colOthersSet = new Set(head);
          colKeys = head.concat([otherColsLabel]);
        } else {
          colKeys = sortedCols.map(function (x) { return x[0]; });
        }
      }

      // 2. Agrupa linhas por dim1 (e opcionalmente dim2) e por coluna
      const tree = new Map(); // d1 -> { label, rows, byCol: Map<ck, row[]>, children: Map<d2, { label, rows, byCol }> }
      const byColGrand = new Map();
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const d1 = rowDimSpecs.length >= 1 ? readDimLabel(rowDimSpecs[0], r) : grandTotalLabel;
        let ck = "__all__";
        if (colDimSpec !== null) {
          const rawC = readDimLabel(colDimSpec, r);
          ck = colOthersSet && !colOthersSet.has(rawC) ? otherColsLabel : rawC;
        }
        let gArr = byColGrand.get(ck);
        if (!gArr) { gArr = []; byColGrand.set(ck, gArr); }
        gArr.push(r);

        let n1 = tree.get(d1);
        if (!n1) {
          n1 = { label: d1, rows: [], byCol: new Map(), children: new Map() };
          tree.set(d1, n1);
        }
        n1.rows.push(r);
        let c1 = n1.byCol.get(ck);
        if (!c1) { c1 = []; n1.byCol.set(ck, c1); }
        c1.push(r);

        if (rowDimSpecs.length >= 2) {
          const d2 = readDimLabel(rowDimSpecs[1], r);
          let n2 = n1.children.get(d2);
          if (!n2) {
            n2 = { label: d2, rows: [], byCol: new Map() };
            n1.children.set(d2, n2);
          }
          n2.rows.push(r);
          let c2 = n2.byCol.get(ck);
          if (!c2) { c2 = []; n2.byCol.set(ck, c2); }
          c2.push(r);
        }
      }

      const activeColKeys = colDimSpec !== null ? colKeys : ["__all__"];
      const columns = [];
      for (const ck of activeColKeys) {
        for (let mi = 0; mi < measures.length; mi += 1) {
          const m = measures[mi];
          const col = m.colIdx !== null && m.colIdx !== undefined ? blk.columns[m.colIdx] : null;
          columns.push({
            colKey: ck,
            measureIdx: mi,
            colIdx: m.colIdx,
            agg: m.agg,
            col,
            header: colDimSpec !== null
              ? (measures.length > 1 ? ck + " · " + m.name : ck)
              : m.name,
          });
        }
      }
      if (colDimSpec !== null && opts.showRowTotals !== false) {
        for (let mi = 0; mi < measures.length; mi += 1) {
          const m = measures[mi];
          const col = m.colIdx !== null && m.colIdx !== undefined ? blk.columns[m.colIdx] : null;
          columns.push({
            colKey: "__total__",
            measureIdx: mi,
            colIdx: m.colIdx,
            agg: m.agg,
            col,
            header: measures.length > 1 ? grandTotalLabel + " · " + m.name : grandTotalLabel,
            isRowTotalCol: true,
          });
        }
      }

      function computeCells(rowList, byColMap) {
        return columns.map(function (cSpec) {
          const cellRows = cSpec.isRowTotalCol ? rowList : (byColMap.get(cSpec.colKey) || []);
          if (cellRows.length === 0) return { formatted: "—", canonical: null, num: null };
          const agg = aggregate(blockIdx, cSpec.colIdx, cSpec.agg, cellRows);
          const canon = agg && agg.canonical !== undefined ? agg.canonical : null;
          const num = canon !== null ? Number(canon) : null;
          return {
            formatted: formatAggValue(agg, cSpec.col, cSpec.agg),
            canonical: canon,
            num: Number.isFinite(num) ? num : null,
          };
        });
      }

      const expandedSet = opts.expandedSet instanceof Map ? opts.expandedSet : new Map();
      const flatRows = [];
      const sortedD1 = Array.from(tree.values()).sort(function (a, b) {
        return a.label.localeCompare(b.label);
      });
      let minNum = Infinity;
      let maxNum = -Infinity;
      function trackBounds(cells) {
        for (const c of cells) {
          if (c.num !== null) {
            if (c.num < minNum) minNum = c.num;
            if (c.num > maxNum) maxNum = c.num;
          }
        }
      }

      for (const n1 of sortedD1) {
        const hasKids = rowDimSpecs.length >= 2 && n1.children.size > 0;
        const expKey = "pivot:" + (opts.widgetId || "") + ":" + n1.label;
        const isExp = hasKids && expandedSet.get(expKey) === true;
        const cells = computeCells(n1.rows, n1.byCol);
        trackBounds(cells);
        flatRows.push({
          key: expKey,
          depth: 0,
          label: n1.label,
          dimSpec: rowDimSpecs[0] || null,
          dimColIdx: rowDimSpecs[0] ? rowDimSpecs[0].colIdx : undefined,
          rows: n1.rows,
          hasChildren: hasKids,
          isExpanded: isExp,
          isSubtotal: hasKids,
          isGrandTotal: false,
          cells,
        });
        if (isExp) {
          const sortedD2 = Array.from(n1.children.values()).sort(function (a, b) {
            return a.label.localeCompare(b.label);
          });
          for (const n2 of sortedD2) {
            const c2 = computeCells(n2.rows, n2.byCol);
            trackBounds(c2);
            flatRows.push({
              key: expKey + "::" + n2.label,
              depth: 1,
              label: n2.label,
              parentLabel: n1.label,
              dimSpec: rowDimSpecs[1] || null,
              dimColIdx: rowDimSpecs[1] ? rowDimSpecs[1].colIdx : undefined,
              rows: n2.rows,
              hasChildren: false,
              isExpanded: false,
              isSubtotal: false,
              isGrandTotal: false,
              cells: c2,
            });
          }
        }
      }

      const grandCells = computeCells(rows, byColGrand);
      if (opts.showColTotals !== false && rows.length > 0) {
        flatRows.push({
          key: "__grand_total__",
          depth: 0,
          label: grandTotalLabel,
          rows: [],
          hasChildren: false,
          isExpanded: false,
          isSubtotal: false,
          isGrandTotal: true,
          cells: grandCells,
        });
      }

      return {
        columns,
        flatRows,
        grandCells,
        minNum: Number.isFinite(minNum) ? minNum : 0,
        maxNum: Number.isFinite(maxNum) ? maxNum : 0,
        colCapped: colOthersSet !== null,
      };
    }

    function buildTreemapData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const catDim = normalizeDimSpec(blockIdx, opts.catDim !== undefined ? opts.catDim : opts.catColIdx);
      const subDim = normalizeDimSpec(blockIdx, opts.subDim !== undefined ? opts.subDim : opts.subColIdx);
      const valColIdx = opts.valColIdx !== undefined ? opts.valColIdx : null;
      const aggKind = opts.agg || (valColIdx !== null ? "sum" : "count");
      const maxItems = Math.max(1, opts.maxItems || 40);
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const othersLabel = opts.othersLabel || "Outros";
      const valCol = valColIdx !== null ? blk.columns[valColIdx] : null;
      const warnings = [];
      let omittedNeg = 0;

      const byCat = new Map();
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const rawC = readDimRaw(blockIdx, catDim, r);
        const cLbl = rawC === null || rawC === undefined || rawC === "" ? emptyLabel : String(rawC);
        let entry = byCat.get(cLbl);
        if (!entry) { entry = { label: cLbl, rows: [], subs: new Map() }; byCat.set(cLbl, entry); }
        entry.rows.push(r);
        if (subDim !== null) {
          const rawS = readDimRaw(blockIdx, subDim, r);
          const sLbl = rawS === null || rawS === undefined || rawS === "" ? emptyLabel : String(rawS);
          let sArr = entry.subs.get(sLbl);
          if (!sArr) { sArr = []; entry.subs.set(sLbl, sArr); }
          sArr.push(r);
        }
      }

      const nodes = [];
      for (const entry of byCat.values()) {
        if (subDim !== null) {
          const children = [];
          let sumVal = 0;
          for (const [sLbl, sRows] of entry.subs.entries()) {
            const agg = aggregate(blockIdx, valColIdx, aggKind, sRows);
            const v = agg && agg.canonical !== undefined ? Number(agg.canonical) : 0;
            if (!Number.isFinite(v) || v <= 0) { omittedNeg += 1; continue; }
            sumVal += v;
            children.push({
              name: sLbl,
              parentLabel: entry.label,
              value: v,
              formatted: formatAggValue(agg, valCol, aggKind),
              rows: sRows,
            });
          }
          if (children.length > 0 && sumVal > 0) {
            children.sort(function (a, b) { return b.value - a.value; });
            nodes.push({
              name: entry.label,
              value: sumVal,
              formatted: formatNumberDisplay(String(Math.round(sumVal * 1e6) / 1e6), valCol ? valCol.format : null, snapshot),
              rows: entry.rows,
              children,
            });
          }
        } else {
          const agg = aggregate(blockIdx, valColIdx, aggKind, entry.rows);
          const v = agg && agg.canonical !== undefined ? Number(agg.canonical) : 0;
          if (!Number.isFinite(v) || v <= 0) { omittedNeg += 1; continue; }
          nodes.push({
            name: entry.label,
            value: v,
            formatted: formatAggValue(agg, valCol, aggKind),
            rows: entry.rows,
          });
        }
      }
      if (omittedNeg > 0) warnings.push({ kind: "neg_treemap", count: omittedNeg });
      nodes.sort(function (a, b) { return b.value - a.value; });
      let finalNodes = nodes;
      if (nodes.length > maxItems) {
        const keep = Math.max(1, maxItems - 1);
        const head = nodes.slice(0, keep);
        const tailRows = [];
        let tailSum = 0;
        for (let i = keep; i < nodes.length; i += 1) {
          tailSum += nodes[i].value;
          for (const r of nodes[i].rows) tailRows.push(r);
        }
        head.push({
          name: othersLabel,
          value: tailSum,
          formatted: formatNumberDisplay(String(Math.round(tailSum * 1e6) / 1e6), valCol ? valCol.format : null, snapshot),
          rows: tailRows,
          isOthers: true,
        });
        finalNodes = head;
      }
      return { nodes: finalNodes, warnings };
    }

    function buildHeatmapData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const xDim = normalizeDimSpec(blockIdx, opts.xDim !== undefined ? opts.xDim : opts.xColIdx);
      const yDim = normalizeDimSpec(blockIdx, opts.yDim !== undefined ? opts.yDim : opts.yColIdx);
      const valColIdx = opts.valColIdx !== undefined ? opts.valColIdx : null;
      const aggKind = opts.agg || (valColIdx !== null ? "sum" : "count");
      const gran = opts.dateGranularity || "month";
      const maxX = Math.max(1, Math.min(50, opts.maxX || 30));
      const maxY = Math.max(1, Math.min(50, opts.maxY || 30));
      const emptyLabel = opts.emptyLabel || "(Vazio)";
      const valCol = valColIdx !== null ? blk.columns[valColIdx] : null;

      const xOrder = new Map();
      const yOrder = new Map();
      const cellRows = new Map();
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const xi = readBucketInfo(blockIdx, xDim, r, gran, emptyLabel);
        const yi = readBucketInfo(blockIdx, yDim, r, gran, emptyLabel);
        if (!xOrder.has(xi.key)) xOrder.set(xi.key, xi);
        if (!yOrder.has(yi.key)) yOrder.set(yi.key, yi);
        const ck = xi.key + "\u0000" + yi.key;
        let arr = cellRows.get(ck);
        if (!arr) { arr = []; cellRows.set(ck, arr); }
        arr.push(r);
      }

      let xList = Array.from(xOrder.values()).sort(function (a, b) { return a.key.localeCompare(b.key); });
      let yList = Array.from(yOrder.values()).sort(function (a, b) { return a.key.localeCompare(b.key); });
      let capped = false;
      if (xList.length > maxX) { xList = xList.slice(0, maxX); capped = true; }
      if (yList.length > maxY) { yList = yList.slice(0, maxY); capped = true; }

      const cells = [];
      let minVal = Infinity;
      let maxVal = -Infinity;
      for (let xi = 0; xi < xList.length; xi += 1) {
        for (let yi = 0; yi < yList.length; yi += 1) {
          const rs = cellRows.get(xList[xi].key + "\u0000" + yList[yi].key);
          if (!rs || rs.length === 0) continue;
          const agg = aggregate(blockIdx, valColIdx, aggKind, rs);
          const v = agg && agg.canonical !== undefined ? Number(agg.canonical) : 0;
          if (!Number.isFinite(v)) continue;
          if (v < minVal) minVal = v;
          if (v > maxVal) maxVal = v;
          cells.push({
            xi,
            yi,
            xKey: xList[xi].key,
            yKey: yList[yi].key,
            xLabel: xList[xi].label,
            yLabel: yList[yi].label,
            value: v,
            formatted: formatAggValue(agg, valCol, aggKind),
            rows: rs,
          });
        }
      }
      const warnings = capped ? [{ kind: "heatmap_capped", maxX, maxY }] : [];
      return {
        xLabels: xList.map(function (x) { return x.label; }),
        yLabels: yList.map(function (y) { return y.label; }),
        cells,
        minVal: Number.isFinite(minVal) ? minVal : 0,
        maxVal: Number.isFinite(maxVal) ? maxVal : 1,
        warnings,
      };
    }

    function buildFunnelData(blockIdx, opts) {
      const blk = blocks[blockIdx];
      if (!blk) return null;
      const rows = opts.activeRows || getActiveRows(blockIdx, null);
      const catDim = opts.catDim !== undefined ? opts.catDim : opts.catColIdx;
      const valColIdx = opts.valColIdx !== undefined ? opts.valColIdx : null;
      const aggKind = opts.agg || (valColIdx !== null ? "sum" : "count");
      const maxStages = Math.max(1, Number(opts.maxStages) || 8);
      const all = groupByCategory(blockIdx, catDim, valColIdx, aggKind, rows, {
        maxBars: 1000,
        groupOthers: false,
        sort: opts.sort || "value_desc",
        emptyLabel: opts.emptyLabel || "(Vazio)",
        othersLabel: opts.othersLabel || "Outros",
      });
      const warnings = [];
      let omittedNeg = 0;
      const validStages = [];
      for (const it of all) {
        if (!Number.isFinite(it.numericValue) || it.numericValue <= 0) {
          omittedNeg += 1;
          continue;
        }
        validStages.push(it);
      }
      if (omittedNeg > 0) warnings.push({ kind: "neg_funnel", count: omittedNeg });
      let stages = validStages;
      if (validStages.length > maxStages) {
        warnings.push({ kind: "funnel_capped", shown: maxStages, total: validStages.length });
        stages = validStages.slice(0, maxStages);
      }
      const topVal = stages.length > 0 ? stages[0].numericValue : 0;
      const out = stages.map(function (st, idx) {
        const prevVal = idx > 0 ? stages[idx - 1].numericValue : st.numericValue;
        const pctPrev = prevVal > 0 ? Math.round((st.numericValue / prevVal) * 1000) / 10 : 100;
        const pctTop = topVal > 0 ? Math.round((st.numericValue / topVal) * 1000) / 10 : 100;
        return {
          label: st.label,
          value: st.numericValue,
          formatted: st.formatted,
          rows: st.rows,
          pctPrev,
          pctTop,
        };
      });
      return { stages: out, warnings };
    }

    const storeObj = {
      snapshot,
      isMultiSheet: false,
      sheetNames: new Map(snapshot.sheet_id ? [[snapshot.sheet_id, snapshot.sheet_name || ""]] : []),
      blocks,
      stringPool,
      childrenIndex,
      childBlocksOf,
      blockByTypeId,
      colByFieldId,
      ancestorChain,
      isAncestorOrSelf,
      resolveAncestorRow,
      readDimRaw,
      getActiveRows,
      getActiveMask,
      countFormulaErrors,
      countDimFormulaErrors,
      rowsForCategory,
      rowsForCategoryBucket,
      buildCartesianData,
      buildPieData,
      buildWaterfallData,
      buildScatterData,
      buildPivotData,
      buildTreemapData,
      buildHeatmapData,
      buildFunnelData,
      getRawCellDisplay,
      getFormattedCell,
      getRowLabel,
      aggregate,
      formatAggValue,
      groupByCategory,
      computeGanttItems,
      forSheet: function () {
        return storeObj;
      },
    };
    return storeObj;
  }

  function createStore(snapshot) {
    if (snapshot && Array.isArray(snapshot.sheets) && snapshot.sheets.length > 0) {
      const sheetStores = new Map();
      const sheetNames = new Map();
      for (let i = 0; i < snapshot.sheets.length; i += 1) {
        const s = snapshot.sheets[i];
        const subSnap = Object.assign({}, snapshot, {
          sheet_id: s.sheet_id,
          sheet_name: s.sheet_name,
          data_revision: s.data_revision,
          hidden_records_included: s.hidden_records_included,
          blocks: Array.isArray(s.blocks) ? s.blocks : [],
          sheets: [],
        });
        sheetStores.set(s.sheet_id, createSingleSheetStore(subSnap));
        sheetNames.set(s.sheet_id, s.sheet_name || "");
      }
      return {
        snapshot,
        isMultiSheet: true,
        sheetStores,
        sheetNames,
        blocks: [],
        stringPool: Array.isArray(snapshot.string_pool) ? snapshot.string_pool : [],
        forSheet: function (sheetId) {
          return sheetId ? (sheetStores.get(sheetId) || null) : null;
        },
      };
    }
    return createSingleSheetStore(snapshot || {});
  }

  /* ===========================
   * Shared Component Renderers
   * =========================== */

  function issueDescription(issue, strings) {
    if (!issue || !issue.kind) return tr(strings, "issue_generic");
    if (issue.kind.kind === "missing_sheet") return tr(strings, "issue_missing_sheet");
    if (issue.kind.kind === "missing_block") return tr(strings, "issue_missing_block");
    if (issue.kind.kind === "missing_field") return tr(strings, "issue_missing_field");
    if (issue.kind.kind === "incompatible_field_kind") {
      return tr(strings, "issue_incompatible_kind", issue.kind.found || "?");
    }
    return tr(strings, "issue_generic");
  }

  function renderDegraded(body, widgetIssues, strings) {
    const box = createEl("div", "ndv-degraded");
    const first = widgetIssues[0];
    const badge =
      first && first.kind && first.kind.kind === "missing_sheet"
        ? tr(strings, "badge_missing_sheet")
        : first && first.kind && first.kind.kind === "missing_block"
          ? tr(strings, "badge_missing_block")
          : first && first.kind && first.kind.kind === "missing_field"
            ? tr(strings, "badge_missing_field")
            : tr(strings, "badge_incompatible_kind");
    box.appendChild(createEl("div", "ndv-degraded-badge", badge));
    for (const iss of widgetIssues) {
      box.appendChild(createEl("div", "", issueDescription(iss, strings)));
    }
    body.appendChild(box);
  }

  /* ===========================
   * Extensible Widget Registry (D26)
   * =========================== */

  const widgetRegistry = new Map();

  function registerWidget(widgetType, spec) {
    widgetRegistry.set(widgetType, spec);
  }

  function getWidgetSpec(widgetType) {
    return widgetRegistry.get(widgetType) || null;
  }

  function listWidgetSpecs() {
    return Array.from(widgetRegistry.entries()).map(function (pair) {
      return Object.assign({ type: pair[0] }, pair[1]);
    });
  }

  function renderKpiWidget(ctx) {
    const { body, badgesEl, widget, store, selections, strings, variant } = ctx;
    const cfg = widget.config || {};
    const valBind = getBinding(widget, "value");
    const baseTid = resolveBaseTypeId(widget);
    if (!baseTid) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const bIdx = store.blockByTypeId.get(baseTid);
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    let colIdx = null;
    let col = null;
    if (valBind && valBind.field_id) {
      const ref = store.colByFieldId.get(valBind.field_id);
      if (ref && ref.blockIdx === bIdx) {
        colIdx = ref.colIdx;
        col = store.blocks[bIdx].columns[colIdx];
      }
    }
    const errCount = colIdx !== null ? store.countFormulaErrors(bIdx, [colIdx], activeRows) : 0;
    if (errCount > 0) {
      appendWidgetBadge(
        badgesEl,
        "ndv-formula-err-badge",
        tr(strings, "formula_errors_ignored", errCount),
        { "data-formula-errors": errCount }
      );
    }
    const aggKind = cfg.agg || "count";
    const aggRes = store.aggregate(bIdx, colIdx, aggKind, activeRows);
    const formatted = store.formatAggValue(aggRes, col, aggKind);
    const accentHex = resolveColorBinding(cfg.accent_color, "accent", variant);

    const wrap = createEl("div", "ndv-kpi-wrap");
    wrap.style.borderLeftColor = accentHex;

    const valEl = createEl("div", "ndv-kpi-value", formatted);
    valEl.title = formatted;
    if (aggRes && aggRes.canonical !== undefined && Array.isArray(cfg.conditional_rules) && cfg.conditional_rules.length > 0) {
      const cFmt = evaluateConditionalFormat(Number(aggRes.canonical), cfg.conditional_rules, variant, 0, Math.max(1, Number(aggRes.canonical) || 1));
      if (cFmt) {
        if (cFmt.fg) valEl.style.color = cFmt.fg;
        if (cFmt.matchedColor) wrap.style.borderLeftColor = cFmt.matchedColor;
        valEl.setAttribute("data-cond-applied", "true");
      }
    }
    wrap.appendChild(valEl);

    // Meta e variação (D33): meta fixa (`cfg.target_value`) ou campo de meta (`role: "target"`)
    let targetNum = null;
    let targetFormatted = null;
    const targetBind = getBinding(widget, "target");
    if (targetBind && targetBind.field_id) {
      const tRef = store.colByFieldId.get(targetBind.field_id);
      if (tRef && tRef.blockIdx === bIdx) {
        const tAggKind = cfg.target_agg || aggKind;
        const tAgg = store.aggregate(bIdx, tRef.colIdx, tAggKind, activeRows);
        if (tAgg && tAgg.canonical !== undefined && tAgg.canonical !== null) {
          const tn = Number(tAgg.canonical);
          if (Number.isFinite(tn)) {
            targetNum = tn;
            targetFormatted = store.formatAggValue(tAgg, store.blocks[bIdx].columns[tRef.colIdx], tAggKind);
          }
        }
      }
    } else if (cfg.target_value !== null && cfg.target_value !== undefined && cfg.target_value !== "") {
      const tn = Number(cfg.target_value);
      if (Number.isFinite(tn)) {
        targetNum = tn;
        targetFormatted = formatNumberDisplay(String(tn), col ? col.format : null, store.snapshot);
      }
    }

    if (targetNum !== null && aggRes && aggRes.canonical !== undefined && aggRes.canonical !== null) {
      const valNum = Number(aggRes.canonical);
      if (Number.isFinite(valNum)) {
        const diff = valNum - targetNum;
        const higherIsBetter = cfg.higher_is_better !== false;
        const isGood = diff === 0 ? null : higherIsBetter ? diff > 0 : diff < 0;
        const arrow = diff > 0 ? "▲" : diff < 0 ? "▼" : "•";
        const sign = diff > 0 ? "+" : diff < 0 ? "−" : "";
        const absDiffFmt = formatNumberDisplay(String(Math.abs(diff)), col ? col.format : null, store.snapshot);
        let pctTxt;
        if (targetNum === 0) {
          pctTxt = "—";
        } else {
          const pct = (diff / Math.abs(targetNum)) * 100;
          const pctSign = pct > 0 ? "+" : pct < 0 ? "−" : "";
          pctTxt = pctSign + Math.abs(pct).toFixed(1).replace(".", store.snapshot.decimal_sep || ",") + "%";
        }
        const metaRow = createEl("div", "ndv-kpi-meta");
        const deltaEl = createEl(
          "span",
          "ndv-kpi-delta",
          arrow + " " + sign + absDiffFmt + " (" + pctTxt + ")"
        );
        deltaEl.style.color = isGood === null ? variant.neutral : isGood ? variant.positive : variant.negative;
        deltaEl.setAttribute("data-kpi-delta-status", isGood === null ? "neutral" : isGood ? "positive" : "negative");
        metaRow.appendChild(deltaEl);
        metaRow.appendChild(
          createEl("span", "ndv-kpi-target", tr(strings, "kpi_target_label", targetFormatted))
        );
        wrap.appendChild(metaRow);
      }
    }

    // Minigráfico temporal inline SVG (D33 — zero ECharts!)
    const sparkBind = getBinding(widget, "sparkline_date");
    if (sparkBind && sparkBind.field_id) {
      const sRef = store.colByFieldId.get(sparkBind.field_id);
      if (sRef && store.isAncestorOrSelf(sRef.blockIdx, bIdx)) {
        const spData = store.buildCartesianData(bIdx, {
          activeRows,
          catDim: sRef,
          measures: [{ colIdx, agg: aggKind, chartType: "line", yAxis: 0, name: "spark" }],
          preset: "line",
          dateGranularity: cfg.sparkline_granularity || "month",
          sort: "auto",
          maxCategories: 60,
          groupOthers: false,
        });
        const pts = (spData && spData.series && spData.series[0] ? spData.series[0].values : []).filter(function (v) {
          return v !== null && v !== undefined && Number.isFinite(v);
        });
        if (pts.length >= 2) {
          const minP = Math.min.apply(null, pts);
          const maxP = Math.max.apply(null, pts);
          const spanP = maxP - minP;
          const W = 180;
          const H = 34;
          const padY = 4;
          const coords = pts.map(function (v, idx) {
            const x = (idx / (pts.length - 1)) * (W - 6) + 3;
            const y = spanP <= 1e-12 ? H / 2 : padY + (1 - (v - minP) / spanP) * (H - padY * 2);
            return [Number(x.toFixed(1)), Number(y.toFixed(1))];
          });
          const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
          svg.setAttribute("class", "ndv-kpi-sparkline");
          svg.setAttribute("viewBox", "0 0 " + W + " " + H);
          svg.setAttribute("preserveAspectRatio", "none");
          const areaPts =
            coords.map(function (c) { return c[0] + "," + c[1]; }).join(" ") +
            " " + coords[coords.length - 1][0] + "," + H + " " + coords[0][0] + "," + H;
          const polyArea = document.createElementNS("http://www.w3.org/2000/svg", "polygon");
          polyArea.setAttribute("points", areaPts);
          polyArea.setAttribute("fill", accentHex);
          polyArea.setAttribute("fill-opacity", "0.14");
          svg.appendChild(polyArea);
          const polyLine = document.createElementNS("http://www.w3.org/2000/svg", "polyline");
          polyLine.setAttribute("points", coords.map(function (c) { return c[0] + "," + c[1]; }).join(" "));
          polyLine.setAttribute("fill", "none");
          polyLine.setAttribute("stroke", accentHex);
          polyLine.setAttribute("stroke-width", "1.8");
          polyLine.setAttribute("stroke-linejoin", "round");
          polyLine.setAttribute("stroke-linecap", "round");
          svg.appendChild(polyLine);
          const last = coords[coords.length - 1];
          const dot = document.createElementNS("http://www.w3.org/2000/svg", "circle");
          dot.setAttribute("cx", String(last[0]));
          dot.setAttribute("cy", String(last[1]));
          dot.setAttribute("r", "2.6");
          dot.setAttribute("fill", accentHex);
          svg.appendChild(dot);
          wrap.appendChild(svg);
        }
      }
    }

    const subText =
      cfg.subtitle ||
      (store.blocks[bIdx].name + " • " + tr(strings, "records_short", activeRows.length));
    wrap.appendChild(createEl("div", "ndv-kpi-sub", subText));
    body.appendChild(wrap);
  }

  function renderBarChartWidget(ctx) {
    const { body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const catBind = getBinding(widget, "category");
    const valBind = getBinding(widget, "value");
    const baseTid = resolveBaseTypeId(widget);
    if (!catBind || !catBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const catRef = store.colByFieldId.get(catBind.field_id);
    if (!catRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    let valColIdx = null;
    let valCol = null;
    if (valBind && valBind.field_id) {
      const vRef = store.colByFieldId.get(valBind.field_id);
      if (vRef && vRef.blockIdx === bIdx) {
        valColIdx = vRef.colIdx;
        valCol = store.blocks[bIdx].columns[valColIdx];
      }
    }

    const aggKind = cfg.agg || "count";
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errDims = [catRef];
    if (valColIdx !== null) errDims.push({ blockIdx: bIdx, colIdx: valColIdx });
    const errCount = store.countDimFormulaErrors(bIdx, errDims, activeRows);
    if (errCount > 0) {
      appendWidgetBadge(
        badgesEl,
        "ndv-formula-err-badge",
        tr(strings, "formula_errors_ignored", errCount),
        { "data-formula-errors": errCount }
      );
    }
    const items = store.groupByCategory(bIdx, catRef, valColIdx, aggKind, activeRows, {
      maxBars: cfg.max_bars || 20,
      groupOthers: cfg.group_others !== false,
      sort: cfg.sort || "value_desc",
      emptyLabel: tr(strings, "empty_value"),
      othersLabel: tr(strings, "others_label"),
    });

    if (items.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }

    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }

    const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
    const curSelLabel = ownSel ? ownSel.label : null;
    const isHorizontal = cfg.orientation === "horizontal";
    const primaryColor = resolveColorBinding(cfg.color, "series_0", variant);
    const activeColor = variant.accent;
    const othersColor = variant.neutral;
    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);

    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "bar_chart";
    host.dataset.barCount = String(items.length);
    body.appendChild(host);

    const labels = items.map(function (it) { return it.label; });
    const formattedVals = items.map(function (it) {
      return store.formatAggValue({ kind: "number", canonical: it.canonical }, valCol, aggKind);
    });
    const barMinV = items.reduce(function (m, x) { return Math.min(m, x.numericValue); }, Infinity);
    const barMaxV = items.reduce(function (m, x) { return Math.max(m, x.numericValue); }, -Infinity);
    const seriesData = items.map(function (it, idx) {
      const isSelected = curSelLabel === it.label;
      const isNeg = it.numericValue < 0;
      const cFmt = Array.isArray(cfg.conditional_rules) && cfg.conditional_rules.length > 0
        ? evaluateConditionalFormat(it.numericValue, cfg.conditional_rules, variant, barMinV, barMaxV)
        : null;
      const fill = isSelected ? activeColor : (cFmt && cFmt.matchedColor) ? cFmt.matchedColor : it.isOthers ? othersColor : primaryColor;
      return {
        value: it.numericValue,
        itemStyle: {
          color: fill,
          borderRadius: isHorizontal
            ? (isNeg ? [4, 0, 0, 4] : [0, 4, 4, 0])
            : (isNeg ? [0, 0, 4, 4] : [4, 4, 0, 0]),
          opacity: curSelLabel && !isSelected ? 0.42 : 1,
        },
        label: {
          position: isHorizontal
            ? (isNeg ? "left" : "right")
            : (isNeg ? "bottom" : "top"),
        },
        _nestorIdx: idx,
      };
    });

    const catAxis = {
      type: "category",
      data: labels,
      inverse: isHorizontal,
      axisLine: { lineStyle: { color: splitLineColor } },
      axisTick: { show: false },
      axisLabel: {
        color: mutedText,
        fontSize: 11,
        width: isHorizontal ? 110 : 84,
        overflow: "truncate",
      },
    };
    const valAxis = {
      type: "value",
      splitLine: { lineStyle: { color: splitLineColor } },
      axisLabel: { color: mutedText, fontSize: 11 },
    };

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      tooltip: {
        trigger: "axis",
        axisPointer: { type: "shadow" },
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (params) {
          const p = Array.isArray(params) ? params[0] : params;
          if (!p) return "";
          const idx = p.dataIndex;
          const it = items[idx];
          if (!it) return "";
          const div = document.createElement("div");
          const s1 = document.createElement("strong");
          s1.textContent = it.label;
          div.appendChild(s1);
          div.appendChild(document.createElement("br"));
          div.appendChild(
            document.createTextNode(
              formattedVals[idx] + " (" + tr(strings, "records_short", it.rowCount) + ")"
            )
          );
          return div;
        },
      },
      grid: {
        left: isHorizontal ? 10 : 12,
        right: isHorizontal ? 48 : 12,
        top: 16,
        bottom: 10,
        containLabel: true,
      },
      xAxis: isHorizontal ? valAxis : catAxis,
      yAxis: isHorizontal ? catAxis : valAxis,
      series: [
        {
          type: "bar",
          data: seriesData,
          barMaxWidth: 42,
          label: {
            show: cfg.show_values !== false && items.length <= 16,
            position: isHorizontal ? "right" : "top",
            color: mutedText,
            fontSize: 10.5,
            formatter: function (p) {
              return formattedVals[p.dataIndex] || "";
            },
          },
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (ctx.card) ctx.card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const it = items[params.dataIndex];
      if (it && callbacks && callbacks.onToggleSelection && it.rows.length > 0) {
        const nativeEv = params.event && params.event.event;
        const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
        const headLabels = it.isOthers
          ? new Set(items.filter(function (x) { return !x.isOthers; }).map(function (x) { return x.label; }))
          : null;
        const intrinsicRows = store.rowsForCategory(
          bIdx,
          catRef,
          it.label,
          Boolean(it.isOthers),
          headLabels,
          tr(strings, "empty_value")
        );
        callbacks.onToggleSelection(bIdx, {
          sheetId: store.snapshot.sheet_id || null,
          blockIdx: bIdx,
          rows: intrinsicRows.length > 0 ? intrinsicRows : it.rows,
          label: it.label,
          itemKey: it.label,
          additive,
          sourceWidgetId: widget.id,
          widgetTitle: widget.title || tr(strings, "default_bar"),
        });
      }
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () {
        try { chart.resize(); } catch (_) {}
      });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderNestedTableWidget(ctx) {
    const { body, badgesEl, widget, store, selections, expandedSet, callbacks, strings, variant } = ctx;
    const cfg = widget.config || {};
    const rootBind = getBinding(widget, "root_block");
    if (!rootBind) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const rootBIdx = store.blockByTypeId.get(rootBind.type_id);
    if (rootBIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }

    const onToggleExpand = (callbacks && callbacks.onToggleExpand) || function () {};
    const onToggleSelection = callbacks && callbacks.onToggleSelection;

    const cfgByBlockIdx = new Map();
    const childCfgOrder = new Map();
    const blockBinds = getBindings(widget, "table_block");
    const fieldBinds = getBindings(widget, "table_field");

    for (const bb of blockBinds) {
      const bi = store.blockByTypeId.get(bb.type_id);
      if (bi === undefined) continue;
      const cols = [];
      for (const fb of fieldBinds) {
        if (fb.type_id !== bb.type_id || !fb.field_id) continue;
        const ref = store.colByFieldId.get(fb.field_id);
        if (ref && ref.blockIdx === bi && !cols.includes(ref.colIdx)) {
          cols.push(ref.colIdx);
        }
      }
      const defExp = Boolean(bb.options && bb.options.default_expanded);
      cfgByBlockIdx.set(bi, { cols, defaultExpanded: defExp });
      const pIdx = store.blocks[bi].parent_block_idx;
      if (pIdx !== null && pIdx !== undefined) {
        if (!childCfgOrder.has(pIdx)) childCfgOrder.set(pIdx, []);
        if (!childCfgOrder.get(pIdx).includes(bi)) childCfgOrder.get(pIdx).push(bi);
      }
    }

    const rootCfg = cfgByBlockIdx.get(rootBIdx) || { cols: [], defaultExpanded: false };
    const rowOpts = widgetRowOpts(cfg);
    const rootRows = store.getActiveRows(rootBIdx, selections, widget.id, rowOpts);

    // Máscaras de filtro cruzado para blocos filhos quando outro widget filtra um nível abaixo
    const activeEntries = listActiveSelections(selections, store.snapshot.sheet_id || null);
    const childMasks = new Map();
    for (const bi of cfgByBlockIdx.keys()) {
      if (bi === rootBIdx) continue;
      const hasOtherFilterOnChild = activeEntries.some(function (e) {
        return e.blockIdx === bi && e.sourceWidgetId && e.sourceWidgetId !== widget.id;
      });
      if (hasOtherFilterOnChild || rowOpts.filterBySelectedChildren) {
        childMasks.set(bi, store.getActiveMask(bi, selections, widget.id, rowOpts));
      }
    }

    // Contagem de erros de fórmula ignorados nas colunas exibidas pela tabela (respeitando filtros)
    let tableErrCount = 0;
    const rootBlockForErr = store.blocks[rootBIdx];
    const rootColsForErr =
      rootCfg.cols.length > 0
        ? rootCfg.cols
        : rootBlockForErr.columns.map(function (_, idx) { return idx; });
    tableErrCount += store.countFormulaErrors(rootBIdx, rootColsForErr, rootRows);
    for (const [bi, bCfg] of cfgByBlockIdx.entries()) {
      if (bi === rootBIdx) continue;
      const blkC = store.blocks[bi];
      const colsC =
        bCfg.cols.length > 0
          ? bCfg.cols
          : blkC.columns.map(function (_, idx) { return idx; });
      const childActiveRows = store.getActiveRows(bi, selections, widget.id, rowOpts);
      tableErrCount += store.countFormulaErrors(bi, colsC, childActiveRows);
    }
    if (tableErrCount > 0) {
      appendWidgetBadge(
        badgesEl,
        "ndv-formula-err-badge",
        tr(strings, "formula_errors_ignored", tableErrCount),
        { "data-formula-errors": tableErrCount }
      );
    }

    const allowDefaultExpand = rootRows.length <= 500;
    const flatRows = [];

    function pushSubtree(bIdx, rowIdx, depth) {
      const childBIdxs = childCfgOrder.get(bIdx) || [];
      let hasChildren = false;
      for (let i = 0; i < childBIdxs.length; i += 1) {
        const cb = childBIdxs[i];
        const csr = store.childrenIndex[cb];
        if (!csr) continue;
        const mask = childMasks.get(cb);
        const start = csr.offsets[rowIdx];
        const end = csr.offsets[rowIdx + 1];
        for (let j = start; j < end; j += 1) {
          if (!mask || mask[csr.rows[j]] === 1) {
            hasChildren = true;
            break;
          }
        }
        if (hasChildren) break;
      }
      const key = widget.id + ":" + bIdx + ":" + rowIdx;
      const bCfg = cfgByBlockIdx.get(bIdx);
      const isExpanded = expandedSet.has(key)
        ? expandedSet.get(key)
        : allowDefaultExpand && Boolean(bCfg && bCfg.defaultExpanded);

      flatRows.push({ bIdx, rowIdx, depth, hasChildren, isExpanded, key });

      if (hasChildren && isExpanded) {
        for (let i = 0; i < childBIdxs.length; i += 1) {
          const cb = childBIdxs[i];
          const csr = store.childrenIndex[cb];
          if (!csr) continue;
          const mask = childMasks.get(cb);
          const start = csr.offsets[rowIdx];
          const end = csr.offsets[rowIdx + 1];
          for (let j = start; j < end; j += 1) {
            const cRow = csr.rows[j];
            if (!mask || mask[cRow] === 1) {
              pushSubtree(cb, cRow, depth + 1);
            }
          }
        }
      }
    }

    for (let i = 0; i < rootRows.length; i += 1) {
      pushSubtree(rootBIdx, rootRows[i], 0);
    }

    const wrap = createEl("div", "ndv-table-wrap");

    // Header showing root columns
    const head = createEl("div", "ndv-table-head");
    const rootBlock = store.blocks[rootBIdx];
    const rootCols = rootCfg.cols.length > 0 ? rootCfg.cols : rootBlock.columns.map(function (_, idx) { return idx; });
    for (const ci of rootCols) {
      const col = rootBlock.columns[ci];
      const cell = createEl("div", "ndv-table-cell" + (col && col.kind === "number" ? " num" : ""), col ? col.name : "");
      head.appendChild(cell);
    }
    wrap.appendChild(head);

    const rules = Array.isArray(cfg.conditional_rules) ? cfg.conditional_rules : [];
    const colRanges = new Map();
    if (rules.length > 0) {
      for (let i = 0; i < flatRows.length; i += 1) {
        const it = flatRows[i];
        const blk = store.blocks[it.bIdx];
        const bCfg = cfgByBlockIdx.get(it.bIdx);
        const cols =
          bCfg && bCfg.cols.length > 0
            ? bCfg.cols
            : blk.columns.map(function (_, idx) { return idx; });
        for (let c = 0; c < cols.length; c += 1) {
          const ci = cols[c];
          const col = blk.columns[ci];
          if (!col || col.kind !== "number") continue;
          const raw = store.getRawCellDisplay(it.bIdx, ci, it.rowIdx);
          if (raw === null || raw === undefined || raw === "") continue;
          const n = Number(raw);
          if (!Number.isFinite(n)) continue;
          const key = it.bIdx + ":" + ci;
          const cur = colRanges.get(key);
          if (!cur) {
            colRanges.set(key, { min: n, max: n });
          } else {
            if (n < cur.min) cur.min = n;
            if (n > cur.max) cur.max = n;
          }
        }
      }
    }

    // Virtualized body
    const scroll = createEl("div", "ndv-table-scroll");
    const spacer = createEl("div", "ndv-table-spacer");
    spacer.style.height = flatRows.length * ROW_HEIGHT + "px";
    scroll.appendChild(spacer);

    function renderVisibleSlice() {
      const viewH = scroll.clientHeight || 260;
      const scrollTop = scroll.scrollTop || 0;
      const start = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
      const end = Math.min(flatRows.length, Math.ceil((scrollTop + viewH) / ROW_HEIGHT) + OVERSCAN);

      const frag = document.createDocumentFragment();
      for (let i = start; i < end; i += 1) {
        const item = flatRows[i];
        const blk = store.blocks[item.bIdx];
        const bCfg = cfgByBlockIdx.get(item.bIdx);
        const cols =
          bCfg && bCfg.cols.length > 0
            ? bCfg.cols
            : blk.columns.map(function (_, idx) {
                return idx;
              });
        const ownSel = findOwnSelection(selections, item.bIdx, widget.id, store.snapshot.sheet_id || null);
        const selArr = ownSel ? ownSel.rows : null;
        const isRowSelected = selArr !== null && selArr.length === 1 && selArr[0] === item.rowIdx;

        const rowEl = createEl(
          "div",
          "ndv-table-row" +
            (item.depth > 0 ? " depth-1" : "") +
            (isRowSelected ? " selected-row" : "")
        );
        rowEl.style.top = i * ROW_HEIGHT + "px";
        rowEl.style.paddingLeft = 8 + item.depth * 18 + "px";

        if (item.hasChildren) {
          const expBtn = createEl("button", "ndv-expand-btn", item.isExpanded ? "▼" : "▶");
          expBtn.type = "button";
          expBtn.title = item.isExpanded ? tr(strings, "collapse") : tr(strings, "expand");
          expBtn.addEventListener("click", function (ev) {
            ev.stopPropagation();
            onToggleExpand(item.key, !item.isExpanded);
          });
          rowEl.appendChild(expBtn);
        } else {
          rowEl.appendChild(createEl("span", "ndv-expand-btn", ""));
        }

        if (item.depth > 0) {
          rowEl.appendChild(createEl("span", "ndv-block-tag", blk.name));
        }

        for (let c = 0; c < cols.length; c += 1) {
          const ci = cols[c];
          const col = blk.columns[ci];
          const txt = store.getFormattedCell(item.bIdx, ci, item.rowIdx);
          const isNum = Boolean(col && col.kind === "number");
          const cell = createEl("div", "ndv-table-cell" + (isNum ? " num" : ""));
          cell.title = txt;
          let appliedBar = false;
          if (isNum && rules.length > 0 && variant) {
            const raw = store.getRawCellDisplay(item.bIdx, ci, item.rowIdx);
            const num = raw !== null && raw !== undefined && raw !== "" ? Number(raw) : NaN;
            if (Number.isFinite(num)) {
              const rng = colRanges.get(item.bIdx + ":" + ci) || { min: 0, max: Math.max(1, num) };
              const cf = evaluateConditionalFormat(num, rules, variant, rng.min, rng.max);
              if (cf) {
                if (cf.bg) cell.style.background = cf.bg;
                if (cf.fg) cell.style.color = cf.fg;
                if (cf.barPct !== undefined) {
                  const bar = createEl("div", "ndv-cond-bar");
                  bar.style.width = cf.barPct + "%";
                  bar.style.background = cf.barColor || variant.accent;
                  cell.appendChild(bar);
                  cell.appendChild(createEl("span", "ndv-cond-txt", txt));
                  appliedBar = true;
                }
                cell.setAttribute("data-cond-applied", "true");
              }
            }
          }
          if (!appliedBar) {
            cell.textContent = txt;
          }
          rowEl.appendChild(cell);
        }

        rowEl.addEventListener("click", function (ev) {
          if (!widgetCanEmit(cfg)) return;
          if (onToggleSelection) {
            onToggleSelection(item.bIdx, {
              sheetId: store.snapshot.sheet_id || null,
              blockIdx: item.bIdx,
              rows: [item.rowIdx],
              rowIdx: item.rowIdx,
              itemKey: "row:" + item.rowIdx,
              additive: Boolean(ev && (ev.ctrlKey || ev.metaKey)),
              label: store.getRowLabel(item.bIdx, item.rowIdx),
              sourceWidgetId: widget.id,
              widgetTitle: widget.title || tr(strings, "default_table"),
            });
          }
        });
        frag.appendChild(rowEl);
      }
      spacer.replaceChildren(frag);
    }

    scroll.addEventListener("scroll", renderVisibleSlice, { passive: true });
    wrap.appendChild(scroll);

    // Optional totals footer for root block
    if (cfg.show_totals) {
      const foot = createEl("div", "ndv-table-foot");
      for (let i = 0; i < rootCols.length; i += 1) {
        const ci = rootCols[i];
        const col = rootBlock.columns[ci];
        let text = "";
        if (i === 0) {
          text = tr(strings, "total_with_count", rootRows.length);
        } else if (col && col.kind === "number") {
          const agg = store.aggregate(rootBIdx, ci, "sum", rootRows);
          text = store.formatAggValue(agg, col, "sum");
        }
        foot.appendChild(createEl("div", "ndv-table-cell" + (col && col.kind === "number" ? " num" : ""), text));
      }
      wrap.appendChild(foot);
    }

    body.appendChild(wrap);
    renderVisibleSlice();
  }

  function renderGanttWidget(ctx) {
    const { body, badgesEl, widget, store, selections, callbacks, strings, variant } = ctx;
    const cfg = widget.config || {};
    const onToggleSelection = callbacks && callbacks.onToggleSelection;
    const startBind = getBinding(widget, "start_date");
    const endBind = getBinding(widget, "end_date");
    const taskBind = getBinding(widget, "task");
    const progBind = getBinding(widget, "progress");

    if (!startBind || !endBind || !startBind.field_id || !endBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "configure_gantt_dates")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const startRef = startBind.field_id ? store.colByFieldId.get(startBind.field_id) : null;
    const endRef = endBind.field_id ? store.colByFieldId.get(endBind.field_id) : null;
    if (!startRef || !endRef || startRef.blockIdx !== bIdx || endRef.blockIdx !== bIdx) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "configure_gantt_dates")));
      return;
    }
    const taskRef = taskBind && taskBind.field_id ? store.colByFieldId.get(taskBind.field_id) : null;
    const progRef = progBind && progBind.field_id ? store.colByFieldId.get(progBind.field_id) : null;

    const doneColor = resolveColorBinding(cfg.done_color, "positive", variant);
    const remainingColor = resolveColorBinding(cfg.remaining_color, "neutral", variant);
    const zeroColor = resolveColorBinding(cfg.zero_color, "accent", variant);

    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const ganttCols = [startRef.colIdx, endRef.colIdx];
    if (taskRef && taskRef.blockIdx === bIdx) ganttCols.push(taskRef.colIdx);
    if (progRef && progRef.blockIdx === bIdx) ganttCols.push(progRef.colIdx);
    const ganttErrCount = store.countFormulaErrors(bIdx, ganttCols, activeRows);
    if (ganttErrCount > 0) {
      appendWidgetBadge(
        badgesEl,
        "ndv-formula-err-badge",
        tr(strings, "formula_errors_ignored", ganttErrCount),
        { "data-formula-errors": ganttErrCount }
      );
    }
    const gantt = store.computeGanttItems(
      bIdx,
      {
        startColIdx: startRef.colIdx,
        endColIdx: endRef.colIdx,
        taskColIdx: taskRef && taskRef.blockIdx === bIdx ? taskRef.colIdx : null,
        progressColIdx: progRef && progRef.blockIdx === bIdx ? progRef.colIdx : null,
      },
      activeRows
    );

    if (!gantt.scale || gantt.items.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_valid_dates")));
      return;
    }

    const startCol = store.blocks[bIdx].columns[startRef.colIdx];
    const isDateAxis = startCol && startCol.values.enc === "date";
    const dateStyle = startCol && startCol.format && startCol.format.date_style;

    const wrap = createEl("div", "ndv-gantt-wrap");
    const axis = createEl("div", "ndv-gantt-axis");
    axis.appendChild(createEl("div", "ndv-gantt-label-col", store.blocks[bIdx].name));
    const trackAxis = createEl("div", "ndv-gantt-track-col");

    // 5 adaptive ticks across [minVal, maxVal]
    const tickCount = 5;
    for (let t = 0; t < tickCount; t += 1) {
      const ratio = t / (tickCount - 1);
      const val = gantt.scale.minVal + gantt.scale.span * ratio;
      const tick = createEl(
        "div",
        "ndv-gantt-tick",
        isDateAxis
          ? formatEpochDays(val, gantt.scale.span > 400 ? "month_year" : dateStyle, store.snapshot.locale)
          : String(Math.round(val))
      );
      tick.style.left = (ratio * 84).toFixed(1) + "%";
      trackAxis.appendChild(tick);
    }
    axis.appendChild(trackAxis);
    wrap.appendChild(axis);

    const scroll = createEl("div", "ndv-gantt-scroll");
    const spacer = createEl("div", "ndv-table-spacer");
    spacer.style.height = gantt.items.length * ROW_HEIGHT + "px";
    scroll.appendChild(spacer);

    function renderVisibleSlice() {
      const viewH = scroll.clientHeight || 240;
      const scrollTop = scroll.scrollTop || 0;
      const start = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
      const end = Math.min(gantt.items.length, Math.ceil((scrollTop + viewH) / ROW_HEIGHT) + OVERSCAN);
      const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
      const selArr = ownSel ? ownSel.rows : null;
      const frag = document.createDocumentFragment();

      for (let i = start; i < end; i += 1) {
        const it = gantt.items[i];
        const isRowSelected = selArr !== null && selArr.length === 1 && selArr[0] === it.rowIdx;
        const rowEl = createEl("div", "ndv-gantt-row" + (isRowSelected ? " selected-row" : ""));
        rowEl.style.top = i * ROW_HEIGHT + "px";

        const lbl = createEl("div", "ndv-gantt-label-col", it.label || "#" + (it.rowIdx + 1));
        lbl.title = it.label || "";
        rowEl.appendChild(lbl);

        const track = createEl("div", "ndv-gantt-track-col");
        if (it.state === "normal" || it.state === "invalid_order") {
          const leftPct = Math.max(0, Math.min(98, it.startRatio * 100));
          const widthPct = Math.max(1.2, (it.endRatio - it.startRatio) * 100);
          const bar = createEl(
            "div",
            "ndv-gantt-bar" +
              (it.state === "invalid_order" ? " invalid" : it.isZero ? " zero" : "")
          );
          bar.style.left = leftPct.toFixed(2) + "%";
          bar.style.width = Math.min(100 - leftPct, widthPct).toFixed(2) + "%";
          if (it.state === "normal") {
            bar.style.background = it.isZero ? zeroColor : remainingColor;
          }
          if (it.state === "normal" && !it.isZero && it.progressRatio > 0) {
            const done = createEl("div", "ndv-gantt-bar-done");
            done.style.width = (it.progressRatio * 100).toFixed(1) + "%";
            done.style.background = doneColor;
            bar.appendChild(done);
          }
          const sTxt = isDateAxis ? formatEpochDays(it.start, dateStyle, store.snapshot.locale) : String(it.start);
          const eTxt = isDateAxis ? formatEpochDays(it.end, dateStyle, store.snapshot.locale) : String(it.end);
          const tipTxt =
            it.state === "invalid_order"
              ? (it.label || tr(strings, "task_fallback")) + "\n" + tr(strings, "gantt_inverted_dates", sTxt, eTxt)
              : (it.label || tr(strings, "task_fallback")) +
                "\n" +
                sTxt +
                " → " +
                eTxt +
                "\n" +
                tr(strings, "gantt_progress", Math.round((it.progressRatio || 0) * 100));
          bar.addEventListener("mousemove", function (ev) {
            showTooltip(tipTxt, ev.clientX, ev.clientY);
          });
          bar.addEventListener("mouseleave", hideTooltip);
          track.appendChild(bar);
        }
        rowEl.appendChild(track);

        rowEl.addEventListener("click", function (ev) {
          hideTooltip();
          if (!widgetCanEmit(cfg)) return;
          if (onToggleSelection) {
            onToggleSelection(bIdx, {
              sheetId: store.snapshot.sheet_id || null,
              blockIdx: bIdx,
              rows: [it.rowIdx],
              rowIdx: it.rowIdx,
              itemKey: "row:" + it.rowIdx,
              additive: Boolean(ev && (ev.ctrlKey || ev.metaKey)),
              label: it.label || store.getRowLabel(bIdx, it.rowIdx),
              sourceWidgetId: widget.id,
              widgetTitle: widget.title || tr(strings, "default_gantt"),
            });
          }
        });
        frag.appendChild(rowEl);
      }
      spacer.replaceChildren(frag);
    }

    scroll.addEventListener("scroll", renderVisibleSlice, { passive: true });
    wrap.appendChild(scroll);
    body.appendChild(wrap);
    renderVisibleSlice();
  }

  function renderCartesianWidget(ctx) {
    const { body, badgesEl, card, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const preset = cfg.preset || "line";
    const catBind = getBinding(widget, "category");
    const serBind = getBinding(widget, "series");
    const valBinds = getBindings(widget, "value");
    if (!catBind || !catBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const catRef = store.colByFieldId.get(catBind.field_id);
    if (!catRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    let serDim = null;
    if (serBind && serBind.field_id) {
      const sRef = store.colByFieldId.get(serBind.field_id);
      if (sRef && store.isAncestorOrSelf(sRef.blockIdx, bIdx)) serDim = sRef;
    }
    const errDims = [catRef];
    if (serDim !== null) errDims.push(serDim);

    const measures = [];
    for (let i = 0; i < valBinds.length; i += 1) {
      const vb = valBinds[i];
      const opts = vb.options || {};
      let colIdx = null;
      let colName = null;
      if (vb.field_id) {
        const vRef = store.colByFieldId.get(vb.field_id);
        if (vRef && vRef.blockIdx === bIdx) {
          colIdx = vRef.colIdx;
          colName = store.blocks[bIdx].columns[colIdx].name;
          errDims.push({ blockIdx: bIdx, colIdx });
        }
      }
      measures.push({
        colIdx,
        agg: opts.agg || cfg.agg || (colIdx !== null ? "sum" : "count"),
        chartType: opts.chart_type || null,
        yAxis: Number(opts.y_axis || 0),
        name: opts.label || colName || store.blocks[bIdx].name,
      });
    }
    if (measures.length === 0) {
      measures.push({ colIdx: null, agg: "count", chartType: null, yAxis: 0, name: store.blocks[bIdx].name });
    }

    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errCount = store.countDimFormulaErrors(bIdx, errDims, activeRows);
    if (errCount > 0) {
      appendWidgetBadge(
        badgesEl,
        "ndv-formula-err-badge",
        tr(strings, "formula_errors_ignored", errCount),
        { "data-formula-errors": errCount }
      );
    }

    const data = store.buildCartesianData(bIdx, {
      activeRows,
      catDim: catRef,
      seriesDim: serDim,
      measures,
      preset,
      dateGranularity: cfg.date_granularity || "none",
      missingDatePolicy: cfg.missing_date_policy || "gap",
      maxCategories: cfg.max_categories || 20,
      groupOthers: cfg.group_others !== false,
      sort: cfg.sort || "auto",
      emptyLabel: tr(strings, "empty_value"),
      othersLabel: tr(strings, "others_label"),
      paretoCumLabel: tr(strings, "pareto_cum_pct"),
      plannedLabel: tr(strings, "scurve_planned"),
      actualLabel: tr(strings, "scurve_actual"),
      sCurveCutoffActual: cfg.s_curve_cutoff_actual !== false,
      actualCutoff: cfg.actual_cutoff || "",
    });

    if (!data || data.categories.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }

    for (const w of data.warnings) {
      if (w.kind === "neg_stacked_100") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_stacked_100"), {
          "data-chart-warn": "neg_stacked_100",
        });
      } else if (w.kind === "neg_pareto") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_pareto", w.count), {
          "data-chart-warn": "neg_pareto",
        });
      }
    }

    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }

    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "cartesian";
    host.dataset.preset = preset;
    host.dataset.barCount = String(data.categories.length);
    body.appendChild(host);

    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);
    const isHorizontal = cfg.orientation === "horizontal" && preset !== "pareto" && preset !== "s_curve" && preset !== "combo";
    const hasSecondYAxis = data.series.some(function (s) { return s.yAxisIndex === 1; });
    const showLegend = cfg.show_legend !== false && (data.series.length > 1 || preset === "pareto" || preset === "s_curve");
    const symbols = ["circle", "rect", "triangle", "diamond", "roundRect", "pin"];
    const targetVal = cfg.target_line && Number.isFinite(Number(cfg.target_line.value))
      ? Number(cfg.target_line.value)
      : null;

    const echartsSeries = data.series.map(function (s, idx) {
      const colHex = variant.series[idx % variant.series.length] || variant.accent;
      const item = {
        name: s.name,
        type: s.chartType,
        yAxisIndex: isHorizontal ? 0 : (s.yAxisIndex || 0),
        data: s.values,
        itemStyle: { color: colHex },
        lineStyle: { width: 2.2, type: s.dashed ? "dashed" : "solid", color: colHex },
        symbol: symbols[idx % symbols.length],
        symbolSize: 6,
        smooth: false,
        barMaxWidth: 36,
        label: {
          show: Boolean(cfg.show_values) && data.categories.length <= 14 && data.series.length <= 3,
          color: mutedText,
          fontSize: 10,
          position: isHorizontal ? "right" : "top",
          formatter: function (p) {
            const c = s.canonicals[p.dataIndex];
            if (c === null || c === undefined) return "";
            if (preset === "bar_stacked_100" || s.isPercentAxis) return c;
            return store.formatAggValue({ kind: "number", canonical: c }, s.col, s.agg);
          },
        },
      };
      if (s.stack) item.stack = s.stack;
      if (s.isArea) item.areaStyle = { opacity: 0.24, color: colHex };
      if (s.chartType === "line" && data.categories.length > 2000) item.sampling = "lttb";

      const markLines = [];
      if (idx === 0 && targetVal !== null) {
        markLines.push({
          yAxis: isHorizontal ? undefined : targetVal,
          xAxis: isHorizontal ? targetVal : undefined,
          name: (cfg.target_line && cfg.target_line.label) || "Meta",
          lineStyle: { color: variant.negative, type: "dashed", width: 1.5 },
          label: { formatter: ((cfg.target_line && cfg.target_line.label) || "Meta") + ": {c}", color: variant.negative },
        });
      }
      if (s.markLine80) {
        markLines.push({
          yAxis: 80,
          name: "80%",
          lineStyle: { color: variant.neutral, type: "dashed", width: 1.2 },
          label: { formatter: "80%", color: variant.neutral },
        });
      }
      if (markLines.length > 0) {
        item.markLine = { symbol: "none", silent: true, data: markLines };
      }
      return item;
    });

    const catAxis = {
      type: "category",
      data: data.categories.map(function (c) { return c.label; }),
      inverse: isHorizontal,
      axisLine: { lineStyle: { color: splitLineColor } },
      axisTick: { show: false },
      axisLabel: { color: mutedText, fontSize: 11, width: isHorizontal ? 110 : 88, overflow: "truncate" },
    };
    const yAxisPrimary = {
      type: "value",
      min: preset === "bar_stacked_100" && !data.warnings.some(function (w) { return w.kind === "neg_stacked_100"; }) ? 0 : undefined,
      max: preset === "bar_stacked_100" ? 100 : undefined,
      splitLine: { lineStyle: { color: splitLineColor } },
      axisLabel: {
        color: mutedText,
        fontSize: 11,
        formatter: preset === "bar_stacked_100" ? "{value}%" : undefined,
      },
    };
    const yAxisList = hasSecondYAxis
      ? [
          yAxisPrimary,
          {
            type: "value",
            min: preset === "pareto" ? 0 : undefined,
            max: preset === "pareto" ? 100 : undefined,
            splitLine: { show: false },
            axisLabel: {
              color: mutedText,
              fontSize: 11,
              formatter: preset === "pareto" ? "{value}%" : undefined,
            },
          },
        ]
      : yAxisPrimary;

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      tooltip: {
        trigger: "axis",
        axisPointer: { type: preset === "line" || preset === "area" || preset === "s_curve" ? "line" : "shadow" },
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
      },
      legend: showLegend
        ? {
            top: 2,
            type: "scroll",
            textStyle: { color: mutedText, fontSize: 11 },
          }
        : undefined,
      grid: {
        left: 12,
        right: hasSecondYAxis ? 16 : 14,
        top: showLegend ? 32 : 18,
        bottom: 10,
        containLabel: true,
      },
      xAxis: isHorizontal ? yAxisPrimary : catAxis,
      yAxis: isHorizontal ? catAxis : yAxisList,
      series: echartsSeries,
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const cat = data.categories[params.dataIndex];
      if (!cat || !callbacks || !callbacks.onToggleSelection) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      const sObj = data.series[params.seriesIndex || 0];
      const sFilter = sObj && sObj.seriesLabelFilter ? sObj.seriesLabelFilter : null;
      const intrinsicRows = cat.isOthers
        ? cat.rows
        : store.rowsForCategoryBucket(
            bIdx,
            catRef,
            cat.key,
            data.gran,
            tr(strings, "empty_value"),
            serDim,
            sFilter
          );
      if (intrinsicRows.length > 0) {
        const lbl = sFilter ? cat.label + " · " + sFilter : cat.label;
        callbacks.onToggleSelection(bIdx, {
          sheetId: store.snapshot.sheet_id || null,
          blockIdx: bIdx,
          rows: intrinsicRows,
          label: lbl,
          itemKey: cat.key + (sFilter ? "::" + sFilter : ""),
          additive,
          sourceWidgetId: widget.id,
          widgetTitle: widget.title || tr(strings, "w_" + preset),
        });
      }
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () {
        try { chart.resize(); } catch (_) {}
      });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  /* ===========================
   * Interactive Filter Widgets (D35)
   * =========================== */

  function emitFilterChange(callbacks, res) {
    if (!callbacks || !res) return;
    if (typeof callbacks.onSetFilterSelection === "function") {
      callbacks.onSetFilterSelection(res);
    } else if (typeof callbacks.onToggleSelection === "function") {
      if (res.clear && typeof callbacks.onRemoveSelection === "function") {
        callbacks.onRemoveSelection({
          sourceWidgetId: res.sourceWidgetId,
          blockIdx: res.blockIdx,
          sheetId: res.sheetId || null,
        });
      } else {
        callbacks.onToggleSelection(res.blockIdx, Object.assign({ kind: "filter_widget" }, res));
      }
    }
  }

  function renderFilterListWidget(ctx) {
    const { body, widget, store, selections, callbacks, strings } = ctx;
    const cfg = widget.config || {};
    const bind = getBinding(widget, "field");
    if (!bind || !bind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const ref = store.colByFieldId.get(bind.field_id);
    if (bIdx === undefined || !ref || !store.isAncestorOrSelf(ref.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const blk = store.blocks[bIdx];
    const col = store.blocks[ref.blockIdx].columns[ref.colIdx];
    const gran =
      col.values && col.values.enc === "date" && cfg.date_granularity && cfg.date_granularity !== "none"
        ? cfg.date_granularity
        : "none";
    const emp = tr(strings, "empty_value");
    const counts = new Map();
    const rc = blk.row_count || 0;
    for (let r = 0; r < rc; r += 1) {
      const raw = store.readDimRaw(bIdx, ref, r);
      let lbl;
      if (raw === null || raw === undefined || raw === "") {
        lbl = emp;
      } else if (col.values && col.values.enc === "date") {
        lbl = gran !== "none"
          ? formatDateBucketLabel(dateBucketKey(raw, gran), gran, store.snapshot.locale)
          : formatEpochDays(raw, col.format && col.format.date_style, store.snapshot.locale);
      } else {
        lbl = String(raw);
      }
      counts.set(lbl, (counts.get(lbl) || 0) + 1);
    }
    const allOpts = Array.from(counts.entries()).sort(function (a, b) {
      return a[0].localeCompare(b[0]);
    });

    const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
    const activeVals = new Set(
      ownSel && ownSel.filterMeta && Array.isArray(ownSel.filterMeta.values)
        ? ownSel.filterMeta.values
        : []
    );

    const wrap = createEl("div", "ndv-filter-wrap");
    const search = createEl("input", "ndv-filter-search");
    search.type = "search";
    search.placeholder = tr(strings, "filter_search_placeholder");
    wrap.appendChild(search);

    const listEl = createEl("div", "ndv-filter-list");

    function renderItems(query) {
      listEl.replaceChildren();
      const q = String(query || "").trim().toLowerCase();
      for (const [lbl, cnt] of allOpts) {
        if (q && !lbl.toLowerCase().includes(q)) continue;
        const row = createEl("label", "ndv-filter-item");
        const chk = document.createElement("input");
        chk.type = "checkbox";
        chk.checked = activeVals.has(lbl);
        chk.addEventListener("change", function () {
          const next = new Set(activeVals);
          if (chk.checked) next.add(lbl);
          else next.delete(lbl);
          const res = evalFilterWidgetRows(widget, store, { values: Array.from(next) }, strings, ctx.pageId);
          if (res) {
            res.sourceWidgetId = widget.id;
            res.sheetId = store.snapshot.sheet_id || null;
            emitFilterChange(callbacks, res);
          }
        });
        row.appendChild(chk);
        const span = createEl("span", "ndv-filter-item-lbl", lbl);
        span.title = lbl;
        row.appendChild(span);
        row.appendChild(createEl("span", "ndv-filter-item-cnt", String(cnt)));
        listEl.appendChild(row);
      }
    }

    search.addEventListener("input", function () { renderItems(search.value); });
    renderItems("");
    wrap.appendChild(listEl);

    const foot = createEl("div", "ndv-filter-foot");
    foot.appendChild(
      createEl(
        "span",
        "",
        activeVals.size > 0 ? tr(strings, "filter_selected_count", activeVals.size) : String(allOpts.length)
      )
    );
    if (activeVals.size > 0) {
      const clr = createEl("button", "ndv-filter-preset-btn", tr(strings, "filter_clear"));
      clr.type = "button";
      clr.addEventListener("click", function () {
        emitFilterChange(callbacks, {
          blockIdx: bIdx,
          sheetId: store.snapshot.sheet_id || null,
          sourceWidgetId: widget.id,
          clear: true,
        });
      });
      foot.appendChild(clr);
    }
    wrap.appendChild(foot);
    body.appendChild(wrap);
  }

  function renderFilterDateWidget(ctx) {
    const { body, widget, store, selections, callbacks, strings } = ctx;
    const bind = getBinding(widget, "field");
    if (!bind || !bind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const ref = store.colByFieldId.get(bind.field_id);
    if (bIdx === undefined || !ref || !store.isAncestorOrSelf(ref.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const blk = store.blocks[bIdx];
    const col = store.blocks[ref.blockIdx].columns[ref.colIdx];
    const rc = blk.row_count || 0;
    let maxDay = null;
    for (let i = 0; i < rc; i += 1) {
      const d = col.values && col.values.enc === "date" ? store.readDimRaw(bIdx, ref, i) : null;
      if (d !== null && d !== undefined && (maxDay === null || d > maxDay)) maxDay = d;
    }

    const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
    const curStart = (ownSel && ownSel.filterMeta && ownSel.filterMeta.start) || "";
    const curEnd = (ownSel && ownSel.filterMeta && ownSel.filterMeta.end) || "";

    const wrap = createEl("div", "ndv-filter-wrap");
    const inputs = createEl("div", "ndv-filter-inputs");

    const fromBox = createEl("label", "ndv-filter-field");
    fromBox.appendChild(createEl("span", "", tr(strings, "filter_date_from")));
    const fromIn = createEl("input", "ndv-filter-input");
    fromIn.type = "date";
    fromIn.value = curStart;
    fromBox.appendChild(fromIn);

    const toBox = createEl("label", "ndv-filter-field");
    toBox.appendChild(createEl("span", "", tr(strings, "filter_date_to")));
    const toIn = createEl("input", "ndv-filter-input");
    toIn.type = "date";
    toIn.value = curEnd;
    toBox.appendChild(toIn);

    function applyRange(s, e) {
      const res = evalFilterWidgetRows(widget, store, { start: s, end: e }, strings, ctx.pageId);
      if (res) {
        res.sourceWidgetId = widget.id;
        res.sheetId = store.snapshot.sheet_id || null;
        emitFilterChange(callbacks, res);
      }
    }

    fromIn.addEventListener("change", function () { applyRange(fromIn.value, toIn.value); });
    toIn.addEventListener("change", function () { applyRange(fromIn.value, toIn.value); });
    inputs.appendChild(fromBox);
    inputs.appendChild(toBox);
    wrap.appendChild(inputs);

    const presets = createEl("div", "ndv-filter-presets");
    const refDay = maxDay !== null ? maxDay : Math.floor(Date.now() / 86400000);
    const refDate = new Date(refDay * 86400000);
    const presetDefs = [
      [tr(strings, "filter_preset_30d"), epochDaysToIsoDate(refDay - 30), epochDaysToIsoDate(refDay)],
      [
        tr(strings, "filter_preset_month"),
        String(refDate.getUTCFullYear()).padStart(4, "0") + "-" + String(refDate.getUTCMonth() + 1).padStart(2, "0") + "-01",
        epochDaysToIsoDate(refDay),
      ],
      [
        tr(strings, "filter_preset_year"),
        String(refDate.getUTCFullYear()).padStart(4, "0") + "-01-01",
        String(refDate.getUTCFullYear()).padStart(4, "0") + "-12-31",
      ],
    ];
    for (const [lbl, s, e] of presetDefs) {
      const btn = createEl("button", "ndv-filter-preset-btn", lbl);
      btn.type = "button";
      btn.addEventListener("click", function () { applyRange(s, e); });
      presets.appendChild(btn);
    }
    if (curStart || curEnd) {
      const clr = createEl("button", "ndv-filter-preset-btn", tr(strings, "filter_clear"));
      clr.type = "button";
      clr.addEventListener("click", function () { applyRange("", ""); });
      presets.appendChild(clr);
    }
    wrap.appendChild(presets);
    body.appendChild(wrap);
  }

  function renderFilterRangeWidget(ctx) {
    const { body, widget, store, selections, callbacks, strings } = ctx;
    const bind = getBinding(widget, "field");
    if (!bind || !bind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const ref = store.colByFieldId.get(bind.field_id);
    if (bIdx === undefined || !ref || ref.blockIdx !== bIdx) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const blk = store.blocks[bIdx];
    const col = blk.columns[ref.colIdx];
    const rc = blk.row_count || 0;
    let dMin = Infinity;
    let dMax = -Infinity;
    for (let r = 0; r < rc; r += 1) {
      const raw = store.getRawCellDisplay(bIdx, ref.colIdx, r);
      if (raw === null || raw === undefined || raw === "") continue;
      const n = Number(raw);
      if (Number.isFinite(n)) {
        if (n < dMin) dMin = n;
        if (n > dMax) dMax = n;
      }
    }

    const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
    const curMin = ownSel && ownSel.filterMeta && ownSel.filterMeta.min !== null && ownSel.filterMeta.min !== undefined ? String(ownSel.filterMeta.min) : "";
    const curMax = ownSel && ownSel.filterMeta && ownSel.filterMeta.max !== null && ownSel.filterMeta.max !== undefined ? String(ownSel.filterMeta.max) : "";

    const wrap = createEl("div", "ndv-filter-wrap");
    const inputs = createEl("div", "ndv-filter-inputs");

    const minBox = createEl("label", "ndv-filter-field");
    minBox.appendChild(createEl("span", "", tr(strings, "filter_range_min")));
    const minIn = createEl("input", "ndv-filter-input");
    minIn.type = "number";
    minIn.step = "any";
    minIn.placeholder = Number.isFinite(dMin) ? String(dMin) : "";
    minIn.value = curMin;
    minBox.appendChild(minIn);

    const maxBox = createEl("label", "ndv-filter-field");
    maxBox.appendChild(createEl("span", "", tr(strings, "filter_range_max")));
    const maxIn = createEl("input", "ndv-filter-input");
    maxIn.type = "number";
    maxIn.step = "any";
    maxIn.placeholder = Number.isFinite(dMax) ? String(dMax) : "";
    maxIn.value = curMax;
    maxBox.appendChild(maxIn);

    function applyBounds(mn, mx) {
      const res = evalFilterWidgetRows(widget, store, { min: mn, max: mx }, strings, ctx.pageId);
      if (res) {
        res.sourceWidgetId = widget.id;
        res.sheetId = store.snapshot.sheet_id || null;
        emitFilterChange(callbacks, res);
      }
    }

    minIn.addEventListener("change", function () { applyBounds(minIn.value, maxIn.value); });
    maxIn.addEventListener("change", function () { applyBounds(minIn.value, maxIn.value); });
    inputs.appendChild(minBox);
    inputs.appendChild(maxBox);
    wrap.appendChild(inputs);

    const foot = createEl("div", "ndv-filter-foot");
    if (Number.isFinite(dMin) && Number.isFinite(dMax)) {
      const lo = formatNumberDisplay(String(dMin), col.format, store.snapshot);
      const hi = formatNumberDisplay(String(dMax), col.format, store.snapshot);
      foot.appendChild(createEl("span", "", lo + " — " + hi));
    }
    if (curMin !== "" || curMax !== "") {
      const clr = createEl("button", "ndv-filter-preset-btn", tr(strings, "filter_clear"));
      clr.type = "button";
      clr.addEventListener("click", function () { applyBounds("", ""); });
      foot.appendChild(clr);
    }
    wrap.appendChild(foot);
    body.appendChild(wrap);
  }

  /* ===========================
   * Onda 8 Renderers (Pie/Donut, Waterfall, Scatter/Bubble, Bullet/Gauge)
   * =========================== */

  function renderPieDonutWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const catBind = getBinding(widget, "category");
    const valBind = getBinding(widget, "value");
    if (!catBind || !catBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const catRef = store.colByFieldId.get(catBind.field_id);
    if (bIdx === undefined || !catRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    let valColIdx = null;
    let valCol = null;
    if (valBind && valBind.field_id) {
      const vRef = store.colByFieldId.get(valBind.field_id);
      if (vRef && vRef.blockIdx === bIdx) {
        valColIdx = vRef.colIdx;
        valCol = store.blocks[bIdx].columns[valColIdx];
      }
    }
    const aggKind = cfg.agg || (valColIdx !== null ? "sum" : "count");
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errDims = [catRef];
    if (valColIdx !== null) errDims.push({ blockIdx: bIdx, colIdx: valColIdx });
    const errCount = store.countDimFormulaErrors(bIdx, errDims, activeRows);
    if (errCount > 0) {
      appendWidgetBadge(badgesEl, "ndv-formula-err-badge", tr(strings, "formula_errors_ignored", errCount), {
        "data-formula-errors": errCount,
      });
    }
    const pieData = store.buildPieData(bIdx, {
      activeRows,
      catDim: catRef,
      valColIdx,
      agg: aggKind,
      maxSlices: cfg.max_slices || 6,
      groupOthers: cfg.group_others !== false,
      emptyLabel: tr(strings, "empty_value"),
      othersLabel: tr(strings, "others_label"),
    });
    if (!pieData) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    for (const w of pieData.warnings) {
      if (w.kind === "neg_pie") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_pie", w.count), {
          "data-chart-warn": "neg_pie",
        });
      }
    }
    if (pieData.slices.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "pie_donut";
    host.dataset.barCount = String(pieData.slices.length);
    body.appendChild(host);

    const innerPct = Math.max(0, Math.min(75, Number(cfg.inner_radius !== undefined ? cfg.inner_radius : 50)));
    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);
    const totalFmt = formatNumberDisplay(
      String(Math.round(pieData.total * 1e6) / 1e6),
      valCol ? valCol.format : null,
      store.snapshot
    );
    const ownSel = findOwnSelection(selections, bIdx, widget.id, store.snapshot.sheet_id || null);
    const selKeys = new Set(
      ownSel && Array.isArray(ownSel.items)
        ? ownSel.items.map(function (x) { return x.key; })
        : ownSel && ownSel.label ? [ownSel.label] : []
    );

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      title: innerPct >= 30
        ? {
            text: totalFmt,
            left: "center",
            top: "middle",
            textStyle: { fontSize: 15, fontWeight: 700, color: variant.text },
          }
        : undefined,
      tooltip: {
        trigger: "item",
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (p) {
          const sl = pieData.slices[p.dataIndex];
          return (sl ? sl.label : p.name) + ": " + (sl ? sl.formatted : p.value) + " (" + p.percent + "%)";
        },
      },
      legend: cfg.show_legend !== false
        ? { bottom: 2, type: "scroll", textStyle: { color: mutedText, fontSize: 11 } }
        : undefined,
      series: [
        {
          type: "pie",
          radius: innerPct > 0 ? [innerPct + "%", "74%"] : "72%",
          center: ["50%", cfg.show_legend !== false ? "45%" : "50%"],
          label: {
            show: cfg.show_values !== false,
            color: variant.text,
            fontSize: 11,
            formatter: "{b}: {d}%",
          },
          data: pieData.slices.map(function (sl, i) {
            const isActive = selKeys.has(sl.label);
            const col = sl.isOthers ? variant.neutral : variant.series[i % variant.series.length];
            return {
              name: sl.label,
              value: sl.numericValue,
              itemStyle: {
                color: col,
                opacity: selKeys.size > 0 && !isActive ? 0.35 : 1,
                borderColor: variant.surface,
                borderWidth: 1.5,
              },
            };
          }),
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const sl = pieData.slices[params.dataIndex];
      if (!sl || !callbacks || !callbacks.onToggleSelection || sl.rows.length === 0) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      const headLabels = sl.isOthers
        ? new Set(pieData.slices.filter(function (x) { return !x.isOthers; }).map(function (x) { return x.label; }))
        : null;
      const intrinsicRows = store.rowsForCategory(
        bIdx,
        catRef,
        sl.label,
        Boolean(sl.isOthers),
        headLabels,
        tr(strings, "empty_value")
      );
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: intrinsicRows.length > 0 ? intrinsicRows : sl.rows,
        label: sl.label,
        itemKey: sl.label,
        additive,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_donut"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderWaterfallWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const catBind = getBinding(widget, "category");
    const valBind = getBinding(widget, "value");
    if (!catBind || !catBind.field_id || !valBind || !valBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const catRef = store.colByFieldId.get(catBind.field_id);
    const valRef = store.colByFieldId.get(valBind.field_id);
    if (bIdx === undefined || !catRef || !valRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx) || valRef.blockIdx !== bIdx) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errCount = store.countDimFormulaErrors(bIdx, [catRef, valRef], activeRows);
    if (errCount > 0) {
      appendWidgetBadge(badgesEl, "ndv-formula-err-badge", tr(strings, "formula_errors_ignored", errCount), {
        "data-formula-errors": errCount,
      });
    }
    const wf = store.buildWaterfallData(bIdx, {
      activeRows,
      catDim: catRef,
      valColIdx: valRef.colIdx,
      agg: cfg.agg || "sum",
      showTotal: cfg.show_total !== false,
      subtotalCategories: cfg.subtotal_categories || "",
      maxCategories: cfg.max_categories || 20,
      emptyLabel: tr(strings, "empty_value"),
      othersLabel: tr(strings, "others_label"),
      totalLabel: tr(strings, "waterfall_total"),
    });
    if (!wf || wf.steps.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "waterfall";
    host.dataset.barCount = String(wf.steps.length);
    body.appendChild(host);

    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);
    const option = {
      animation: false,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      tooltip: {
        trigger: "axis",
        axisPointer: { type: "shadow" },
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (params) {
          const idx = params && params[0] ? params[0].dataIndex : -1;
          const st = wf.steps[idx];
          if (!st) return "";
          return st.label + ": " + (st.delta > 0 && !st.isTotal ? "+" : "") + st.formatted;
        },
      },
      grid: { left: 12, right: 12, top: 18, bottom: 12, containLabel: true },
      xAxis: {
        type: "category",
        data: wf.steps.map(function (s) { return s.label; }),
        axisLine: { lineStyle: { color: splitLineColor } },
        axisTick: { show: false },
        axisLabel: { color: mutedText, fontSize: 11, width: 84, overflow: "truncate" },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: splitLineColor } },
        axisLabel: { color: mutedText, fontSize: 11 },
      },
      series: [
        {
          name: "base",
          type: "bar",
          stack: "wf",
          silent: true,
          itemStyle: { borderColor: "transparent", color: "transparent" },
          emphasis: { itemStyle: { borderColor: "transparent", color: "transparent" } },
          data: wf.steps.map(function (s) { return s.base; }),
        },
        {
          name: "delta",
          type: "bar",
          stack: "wf",
          barMaxWidth: 40,
          markLine: {
            silent: true,
            symbol: ["none", "none"],
            lineStyle: { type: "dashed", color: mutedText, width: 1.2 },
            label: { show: false },
            data: (wf.connectors || []).map(function (c) {
              return [{ coord: [c.fromIdx, c.value] }, { coord: [c.toIdx, c.value] }];
            }),
          },
          label: {
            show: cfg.show_values !== false,
            position: "top",
            color: variant.text,
            fontSize: 11,
            formatter: function (p) {
              const st = wf.steps[p.dataIndex];
              if (!st) return "";
              return (st.delta > 0 && !st.isTotal && !st.isSubtotal ? "+" : "") + st.formatted;
            },
          },
          data: wf.steps.map(function (s) {
            const col = (s.isTotal || s.isSubtotal) ? variant.neutral : s.delta >= 0 ? variant.positive : variant.negative;
            return {
              value: s.height,
              isSubtotal: Boolean(s.isSubtotal),
              isTotal: Boolean(s.isTotal),
              itemStyle: { color: col, borderRadius: [3, 3, 0, 0] },
            };
          }),
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const st = wf.steps[params.dataIndex];
      if (!st || st.isTotal || st.isSubtotal || !callbacks || !callbacks.onToggleSelection || st.rows.length === 0) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      const intrinsicRows = store.rowsForCategory(
        bIdx,
        catRef,
        st.label,
        Boolean(st.isOthers),
        null,
        tr(strings, "empty_value")
      );
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: intrinsicRows.length > 0 ? intrinsicRows : st.rows,
        label: st.label,
        itemKey: st.label,
        additive,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_waterfall"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderScatterWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const xBind = getBinding(widget, "x");
    const yBind = getBinding(widget, "y");
    if (!xBind || !xBind.field_id || !yBind || !yBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "err_scatter_needs_fields")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const xRef = store.colByFieldId.get(xBind.field_id);
    const yRef = store.colByFieldId.get(yBind.field_id);
    if (bIdx === undefined || !xRef || !yRef || xRef.blockIdx !== bIdx || yRef.blockIdx !== bIdx) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const sizeBind = getBinding(widget, "size");
    const colorBind = getBinding(widget, "color");
    const sizeRef = sizeBind && sizeBind.field_id ? store.colByFieldId.get(sizeBind.field_id) : null;
    const colorRef = colorBind && colorBind.field_id ? store.colByFieldId.get(colorBind.field_id) : null;
    const sizeColIdx = sizeRef && sizeRef.blockIdx === bIdx ? sizeRef.colIdx : null;
    const colorDim = colorRef && store.isAncestorOrSelf(colorRef.blockIdx, bIdx) ? colorRef : null;

    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errDims = [xRef, yRef];
    if (sizeColIdx !== null) errDims.push({ blockIdx: bIdx, colIdx: sizeColIdx });
    if (colorDim !== null) errDims.push(colorDim);
    const errCount = store.countDimFormulaErrors(bIdx, errDims, activeRows);
    if (errCount > 0) {
      appendWidgetBadge(badgesEl, "ndv-formula-err-badge", tr(strings, "formula_errors_ignored", errCount), {
        "data-formula-errors": errCount,
      });
    }

    const sc = store.buildScatterData(bIdx, {
      activeRows,
      xColIdx: xRef.colIdx,
      yColIdx: yRef.colIdx,
      sizeColIdx,
      colorDim,
      useAbsSize: Boolean(cfg.use_abs_size),
      emptyLabel: tr(strings, "empty_value"),
    });
    if (!sc) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    for (const w of sc.warnings) {
      if (w.kind === "neg_bubble") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_bubble", w.count), {
          "data-chart-warn": "neg_bubble",
        });
      } else if (w.kind === "neg_bubble_abs") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_bubble_abs", w.count), {
          "data-chart-warn": "neg_bubble_abs",
        });
      }
    }
    if (sc.totalPts > 5000) {
      appendWidgetBadge(badgesEl, "ndv-sheet-badge", tr(strings, "badge_large_scatter", sc.totalPts), {
        "data-large-scatter": "true",
      });
    }
    if (sc.totalPts === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "scatter";
    host.dataset.barCount = String(sc.totalPts);
    body.appendChild(host);

    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);
    const xCol = store.blocks[bIdx].columns[xRef.colIdx];
    const yCol = store.blocks[bIdx].columns[yRef.colIdx];
    const sizeSpan = Math.max(1e-9, sc.maxSize - sc.minSize);

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      tooltip: {
        trigger: "item",
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (p) {
          const d = p.data;
          if (!d) return "";
          const xTxt = formatNumberDisplay(String(d.value[0]), xCol ? xCol.format : null, store.snapshot);
          const yTxt = formatNumberDisplay(String(d.value[1]), yCol ? yCol.format : null, store.snapshot);
          let out = (d.label || p.seriesName) + "<br>" + (xCol ? xCol.name : "X") + ": " + xTxt + "<br>" + (yCol ? yCol.name : "Y") + ": " + yTxt;
          if (sc.hasSize && d.sizeVal !== null && d.sizeVal !== undefined) {
            out += "<br>Size: " + (d.isNegBubble ? "-" : "") + d.sizeVal;
          }
          return out;
        },
      },
      legend: cfg.show_legend !== false && sc.series.length > 1
        ? { top: 2, type: "scroll", textStyle: { color: mutedText, fontSize: 11 } }
        : undefined,
      grid: { left: 16, right: 16, top: sc.series.length > 1 ? 30 : 16, bottom: 24, containLabel: true },
      xAxis: {
        type: "value",
        name: xCol ? xCol.name : "X",
        nameLocation: "middle",
        nameGap: 18,
        splitLine: { lineStyle: { color: splitLineColor } },
        axisLabel: { color: mutedText, fontSize: 11 },
      },
      yAxis: {
        type: "value",
        name: yCol ? yCol.name : "Y",
        splitLine: { lineStyle: { color: splitLineColor } },
        axisLabel: { color: mutedText, fontSize: 11 },
      },
      series: sc.series.map(function (s, si) {
        const colHex = variant.series[si % variant.series.length];
        return {
          name: s.name,
          type: "scatter",
          large: sc.totalPts > 5000,
          largeThreshold: 5000,
          symbolSize: function (val, params) {
            if (!sc.hasSize) return 10;
            const sz = params && params.data && params.data.sizeVal !== undefined ? params.data.sizeVal : sc.minSize;
            const norm = sc.maxSize === sc.minSize ? 0.5 : (sz - sc.minSize) / sizeSpan;
            return Math.round(9 + Math.sqrt(Math.max(0, norm)) * 28);
          },
          data: s.points.map(function (pt) {
            return {
              value: [pt.x, pt.y],
              rowIdx: pt.rowIdx,
              label: pt.label,
              sizeVal: pt.size,
              isNegBubble: pt.isNegBubble,
              itemStyle: pt.isNegBubble
                ? { color: colHex, opacity: 0.55, borderColor: variant.negative, borderWidth: 2, borderType: "dashed" }
                : { color: colHex, opacity: 0.8 },
            };
          }),
        };
      }),
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      const d = params && params.data;
      if (!d || typeof d.rowIdx !== "number" || !callbacks || !callbacks.onToggleSelection) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: [d.rowIdx],
        rowIdx: d.rowIdx,
        itemKey: "row:" + d.rowIdx,
        additive,
        label: d.label || store.getRowLabel(bIdx, d.rowIdx),
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_scatter"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderGaugeBulletWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const valBind = getBinding(widget, "value");
    const baseTid = resolveBaseTypeId(widget);
    if (!baseTid) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const bIdx = store.blockByTypeId.get(baseTid);
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    let colIdx = null;
    let col = null;
    if (valBind && valBind.field_id) {
      const ref = store.colByFieldId.get(valBind.field_id);
      if (ref && ref.blockIdx === bIdx) {
        colIdx = ref.colIdx;
        col = store.blocks[bIdx].columns[colIdx];
      }
    }
    const errCount = colIdx !== null ? store.countFormulaErrors(bIdx, [colIdx], activeRows) : 0;
    if (errCount > 0) {
      appendWidgetBadge(badgesEl, "ndv-formula-err-badge", tr(strings, "formula_errors_ignored", errCount), {
        "data-formula-errors": errCount,
      });
    }
    const aggKind = cfg.agg || (colIdx !== null ? "sum" : "count");
    const aggRes = store.aggregate(bIdx, colIdx, aggKind, activeRows);
    const formatted = store.formatAggValue(aggRes, col, aggKind);
    const valNum = aggRes && aggRes.canonical !== undefined && aggRes.canonical !== null ? Number(aggRes.canonical) : 0;
    const safeVal = Number.isFinite(valNum) ? valNum : 0;
    const targetNum =
      cfg.target_value !== null && cfg.target_value !== undefined && cfg.target_value !== "" && Number.isFinite(Number(cfg.target_value))
        ? Number(cfg.target_value)
        : null;
    const minVal = cfg.min_value !== null && cfg.min_value !== undefined && Number.isFinite(Number(cfg.min_value)) ? Number(cfg.min_value) : 0;
    const autoMax = Math.max(
      minVal + 1,
      Math.abs(safeVal) * 1.2,
      targetNum !== null ? targetNum * 1.25 : 100
    );
    const maxVal =
      cfg.max_value !== null && cfg.max_value !== undefined && cfg.max_value !== "" && Number.isFinite(Number(cfg.max_value)) && Number(cfg.max_value) > minVal
        ? Number(cfg.max_value)
        : autoMax;
    const span = Math.max(1e-9, maxVal - minVal);
    const higherIsBetter = cfg.higher_is_better !== false;
    const barColor =
      targetNum === null
        ? resolveColorBinding(cfg.accent_color, "accent", variant)
        : (higherIsBetter ? safeVal >= targetNum : safeVal <= targetNum)
          ? variant.positive
          : variant.negative;

    if (cfg.variant === "gauge") {
      const echartsLib = global.nestorECharts;
      if (!echartsLib || typeof echartsLib.init !== "function") {
        body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
        return;
      }
      const host = createEl("div", "ndv-echarts-host");
      host.dataset.chartType = "gauge";
      body.appendChild(host);
      const option = {
        animation: false,
        backgroundColor: "transparent",
        textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
        series: [
          {
            type: "gauge",
            startAngle: 180,
            endAngle: 0,
            min: minVal,
            max: maxVal,
            radius: "92%",
            center: ["50%", "74%"],
            axisLine: {
              lineStyle: {
                width: 14,
                color: [
                  [0.5, mixHex(variant.negative, variant.surface, 0.35)],
                  [0.8, mixHex(variant.neutral, variant.surface, 0.35)],
                  [1, mixHex(variant.positive, variant.surface, 0.35)],
                ],
              },
            },
            pointer: { itemStyle: { color: barColor }, width: 5, length: "64%" },
            axisTick: { show: false },
            splitLine: { length: 8, lineStyle: { color: mixHex(variant.text, variant.surface, 0.5) } },
            axisLabel: { color: mixHex(variant.text, variant.surface, 0.35), fontSize: 10, distance: 12 },
            detail: {
              valueAnimation: false,
              fontSize: 18,
              fontWeight: 700,
              color: variant.text,
              offsetCenter: [0, "14%"],
              formatter: function () { return formatted; },
            },
            data: [{ value: Math.max(minVal, Math.min(maxVal, safeVal)) }],
          },
        ],
      };
      const chart = echartsLib.init(host, null, { renderer: "canvas" });
      applyChartOption(chart, option);
      if (card) card._nestorChart = chart;
      let ro = null;
      if (typeof ResizeObserver === "function") {
        ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
        ro.observe(host);
      }
      trackChartInstance(container, chart, ro);
      return;
    }

    // Padrão: Bullet SVG leve (0 B ECharts!)
    const wrap = createEl("div", "ndv-bullet-wrap");
    const head = createEl("div", "ndv-bullet-head");
    const vEl = createEl("span", "ndv-bullet-val", formatted);
    vEl.style.color = barColor;
    head.appendChild(vEl);
    if (targetNum !== null) {
      const tFmt = formatNumberDisplay(String(targetNum), col ? col.format : null, store.snapshot);
      head.appendChild(createEl("span", "ndv-bullet-meta", tr(strings, "kpi_target_label", tFmt)));
    }
    wrap.appendChild(head);

    const W = 300;
    const H = 42;
    const ratio = function (x) { return Math.max(0, Math.min(1, (x - minVal) / span)); };
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "ndv-bullet-svg");
    svg.setAttribute("viewBox", "0 0 " + W + " " + H);
    svg.setAttribute("preserveAspectRatio", "none");

    // 3 faixas qualitativas de fundo (50%, 80%, 100%)
    const bands = [
      [1.0, mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.08)],
      [0.8, mixHex(variant.surface, variant.text, darkMode ? 0.22 : 0.15)],
      [0.5, mixHex(variant.surface, variant.text, darkMode ? 0.30 : 0.22)],
    ];
    for (const [rEnd, fill] of bands) {
      const rect = document.createElementNS("http://www.w3.org/2000/svg", "rect");
      rect.setAttribute("x", "0");
      rect.setAttribute("y", "6");
      rect.setAttribute("width", String(Number((W * rEnd).toFixed(1))));
      rect.setAttribute("height", "30");
      rect.setAttribute("rx", "4");
      rect.setAttribute("fill", fill);
      svg.appendChild(rect);
    }

    // Barra principal de valor
    const valW = Math.max(2, W * ratio(safeVal));
    const valRect = document.createElementNS("http://www.w3.org/2000/svg", "rect");
    valRect.setAttribute("x", "0");
    valRect.setAttribute("y", "13");
    valRect.setAttribute("width", String(Number(valW.toFixed(1))));
    valRect.setAttribute("height", "16");
    valRect.setAttribute("rx", "3");
    valRect.setAttribute("fill", barColor);
    svg.appendChild(valRect);

    // Marcador de meta vertical
    if (targetNum !== null) {
      const tx = Number((W * ratio(targetNum)).toFixed(1));
      const tLine = document.createElementNS("http://www.w3.org/2000/svg", "line");
      tLine.setAttribute("x1", String(tx));
      tLine.setAttribute("y1", "3");
      tLine.setAttribute("x2", String(tx));
      tLine.setAttribute("y2", "39");
      tLine.setAttribute("stroke", variant.text);
      tLine.setAttribute("stroke-width", "3");
      svg.appendChild(tLine);
    }
    wrap.appendChild(svg);

    const ticks = createEl("div", "ndv-bullet-ticks");
    ticks.appendChild(createEl("span", "", formatNumberDisplay(String(minVal), col ? col.format : null, store.snapshot)));
    ticks.appendChild(createEl("span", "", formatNumberDisplay(String(Math.round(((minVal + maxVal) / 2) * 100) / 100), col ? col.format : null, store.snapshot)));
    ticks.appendChild(createEl("span", "", formatNumberDisplay(String(Math.round(maxVal * 100) / 100), col ? col.format : null, store.snapshot)));
    wrap.appendChild(ticks);
    body.appendChild(wrap);
  }

  registerWidget("kpi", {
    defaultTitleKey: "default_kpi",
    needsECharts: false,
    render: renderKpiWidget,
  });
  registerWidget("pie_donut", {
    defaultTitleKey: "w_donut",
    needsECharts: true,
    render: renderPieDonutWidget,
  });
  registerWidget("waterfall", {
    defaultTitleKey: "w_waterfall",
    needsECharts: true,
    render: renderWaterfallWidget,
  });
  registerWidget("scatter", {
    defaultTitleKey: "w_scatter",
    needsECharts: true,
    render: renderScatterWidget,
  });
  registerWidget("gauge_bullet", {
    defaultTitleKey: "w_bullet",
    needsECharts: false,
    render: renderGaugeBulletWidget,
  });
  registerWidget("bar_chart", {
    defaultTitleKey: "default_bar",
    needsECharts: true,
    render: renderBarChartWidget,
  });
  registerWidget("cartesian", {
    defaultTitleKey: "w_line",
    needsECharts: true,
    render: renderCartesianWidget,
  });
  registerWidget("nested_table", {
    defaultTitleKey: "default_table",
    needsECharts: false,
    render: renderNestedTableWidget,
  });
  registerWidget("gantt", {
    defaultTitleKey: "default_gantt",
    needsECharts: false,
    render: renderGanttWidget,
  });
  /* ===========================
   * Onda 9 Renderers (Pivot Table, Treemap, Heatmap, Funnel)
   * =========================== */

  function renderPivotTableWidget(ctx) {
    const { body, badgesEl, widget, store, selections, expandedSet, callbacks, strings, variant } = ctx;
    const cfg = widget.config || {};
    const rowDimBinds = getBindings(widget, "row_dim");
    const colDimBind = getBinding(widget, "col_dim");
    const valBinds = getBindings(widget, "value");
    const baseTid = resolveBaseTypeId(widget);
    if (!baseTid) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const bIdx = store.blockByTypeId.get(baseTid);
    if (bIdx === undefined) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const rowDimSpecs = [];
    const seenRowDim = new Set();
    const errDims = [];
    for (const rb of rowDimBinds) {
      if (!rb.field_id) continue;
      const ref = store.colByFieldId.get(rb.field_id);
      const rk = ref ? ref.blockIdx + ":" + ref.colIdx : "";
      if (ref && store.isAncestorOrSelf(ref.blockIdx, bIdx) && !seenRowDim.has(rk)) {
        seenRowDim.add(rk);
        rowDimSpecs.push(ref);
        errDims.push(ref);
      }
    }
    let colDimSpec = null;
    if (colDimBind && colDimBind.field_id) {
      const ref = store.colByFieldId.get(colDimBind.field_id);
      if (ref && store.isAncestorOrSelf(ref.blockIdx, bIdx)) {
        colDimSpec = ref;
        errDims.push(ref);
      }
    }
    const measures = [];
    for (const vb of valBinds) {
      const o = vb.options || {};
      let cIdx = null;
      let nm = store.blocks[bIdx].name;
      if (vb.field_id) {
        const ref = store.colByFieldId.get(vb.field_id);
        if (ref && ref.blockIdx === bIdx) {
          cIdx = ref.colIdx;
          nm = store.blocks[bIdx].columns[cIdx].name;
          errDims.push({ blockIdx: bIdx, colIdx: cIdx });
        }
      }
      measures.push({ colIdx: cIdx, agg: o.agg || (cIdx !== null ? "sum" : "count"), name: o.label || nm });
    }
    if (measures.length === 0) {
      measures.push({ colIdx: null, agg: "count", name: store.blocks[bIdx].name });
    }

    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const errCount = store.countDimFormulaErrors(bIdx, errDims, activeRows);
    if (errCount > 0) {
      appendWidgetBadge(badgesEl, "ndv-formula-err-badge", tr(strings, "formula_errors_ignored", errCount), {
        "data-formula-errors": errCount,
      });
    }

    const pivot = store.buildPivotData(bIdx, {
      activeRows,
      rowDimSpecs,
      colDimSpec,
      measures,
      maxCols: cfg.max_cols || 40,
      showRowTotals: cfg.show_row_totals !== false,
      showColTotals: cfg.show_col_totals !== false,
      expandedSet,
      widgetId: widget.id,
      emptyLabel: tr(strings, "empty_value"),
      otherColsLabel: tr(strings, "pivot_other_cols"),
      grandTotalLabel: tr(strings, "pivot_grand_total"),
    });
    if (!pivot || pivot.flatRows.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }

    const wrap = createEl("div", "ndv-pivot-wrap");
    const scroll = createEl("div", "ndv-pivot-scroll");
    const head = createEl("div", "ndv-pivot-head");
    const dimTitle = rowDimSpecs
      .map(function (d) { return store.blocks[d.blockIdx].columns[d.colIdx].name; })
      .join(" › ") || store.blocks[bIdx].name;
    head.appendChild(createEl("div", "ndv-pivot-cell dim", dimTitle));
    for (const cSpec of pivot.columns) {
      const hCell = createEl("div", "ndv-pivot-cell num", cSpec.header);
      hCell.title = cSpec.header;
      head.appendChild(hCell);
    }
    scroll.appendChild(head);

    const ROW_H = 28;
    const OVERSCAN = 8;
    const spacer = createEl("div", "ndv-pivot-spacer");
    spacer.style.height = pivot.flatRows.length * ROW_H + "px";
    spacer.style.width = (160 + pivot.columns.length * 110) + "px";
    scroll.appendChild(spacer);

    const rules = Array.isArray(cfg.conditional_rules) ? cfg.conditional_rules : [];
    const onToggleExpand = (callbacks && callbacks.onToggleExpand) || function () {};
    const onToggleSelection = callbacks && callbacks.onToggleSelection;

    function renderSlice() {
      const viewH = scroll.clientHeight || 240;
      const sTop = scroll.scrollTop || 0;
      const start = Math.max(0, Math.floor(sTop / ROW_H) - OVERSCAN);
      const end = Math.min(pivot.flatRows.length, Math.ceil((sTop + viewH) / ROW_H) + OVERSCAN);
      const frag = document.createDocumentFragment();
      for (let i = start; i < end; i += 1) {
        const it = pivot.flatRows[i];
        const rowEl = createEl(
          "div",
          "ndv-pivot-row" + (it.isGrandTotal ? " grand-total" : it.isSubtotal ? " subtotal" : "")
        );
        rowEl.style.top = i * ROW_H + "px";

        const dimCell = createEl("div", "ndv-pivot-cell dim");
        dimCell.style.paddingLeft = (8 + it.depth * 16) + "px";
        if (it.hasChildren) {
          const btn = createEl("button", "ndv-expand-btn", it.isExpanded ? "▼" : "▶");
          btn.type = "button";
          btn.addEventListener("click", function (ev) {
            ev.stopPropagation();
            onToggleExpand(it.key, !it.isExpanded);
          });
          dimCell.appendChild(btn);
        }
        const lblSpan = createEl("span", "", it.label);
        lblSpan.title = it.label;
        dimCell.appendChild(lblSpan);
        rowEl.appendChild(dimCell);

        for (let ci = 0; ci < it.cells.length; ci += 1) {
          const cellObj = it.cells[ci];
          const td = createEl("div", "ndv-pivot-cell num");
          if (!it.isGrandTotal && cellObj.num !== null && rules.length > 0) {
            const cf = evaluateConditionalFormat(cellObj.num, rules, variant, pivot.minNum, pivot.maxNum);
            if (cf) {
              if (cf.bg) td.style.background = cf.bg;
              if (cf.fg) td.style.color = cf.fg;
              if (cf.barPct !== undefined) {
                const bar = createEl("div", "ndv-cond-bar");
                bar.style.width = Math.max(2, cf.barPct) + "%";
                bar.style.background = cf.barColor || variant.accent;
                td.appendChild(bar);
              }
              td.setAttribute("data-cond-applied", "true");
            }
          }
          td.appendChild(createEl("span", "ndv-cond-txt", cellObj.formatted));
          rowEl.appendChild(td);
        }

        if (!it.isGrandTotal && it.rows.length > 0) {
          rowEl.addEventListener("click", function (ev) {
            if (!widgetCanEmit(cfg) || !onToggleSelection) return;
            const intrinsicRows =
              it.dimSpec && it.depth === 0
                ? store.rowsForCategory(bIdx, it.dimSpec, it.label, false, null, tr(strings, "empty_value"))
                : it.rows;
            onToggleSelection(bIdx, {
              sheetId: store.snapshot.sheet_id || null,
              blockIdx: bIdx,
              rows: intrinsicRows.length > 0 ? intrinsicRows : it.rows,
              label: it.parentLabel ? it.parentLabel + " › " + it.label : it.label,
              itemKey: it.key,
              additive: Boolean(ev && (ev.ctrlKey || ev.metaKey)),
              sourceWidgetId: widget.id,
              widgetTitle: widget.title || tr(strings, "w_pivot_table"),
            });
          });
        }
        frag.appendChild(rowEl);
      }
      spacer.replaceChildren(frag);
    }

    scroll.addEventListener("scroll", renderSlice, { passive: true });
    wrap.appendChild(scroll);
    body.appendChild(wrap);
    renderSlice();
  }

  function renderTreemapWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const catBind = getBinding(widget, "category");
    const subBind = getBinding(widget, "sub_category");
    const valBind = getBinding(widget, "value");
    if (!catBind || !catBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const catRef = store.colByFieldId.get(catBind.field_id);
    if (bIdx === undefined || !catRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const subRef = subBind && subBind.field_id ? store.colByFieldId.get(subBind.field_id) : null;
    const valRef = valBind && valBind.field_id ? store.colByFieldId.get(valBind.field_id) : null;
    const subDim = subRef && store.isAncestorOrSelf(subRef.blockIdx, bIdx) ? subRef : null;
    const valColIdx = valRef && valRef.blockIdx === bIdx ? valRef.colIdx : null;
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const tm = store.buildTreemapData(bIdx, {
      activeRows,
      catDim: catRef,
      subDim,
      valColIdx,
      agg: cfg.agg || (valColIdx !== null ? "sum" : "count"),
      maxItems: cfg.max_items || 40,
      emptyLabel: tr(strings, "empty_value"),
      othersLabel: tr(strings, "others_label"),
    });
    if (!tm) return;
    for (const w of tm.warnings) {
      if (w.kind === "neg_treemap") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_treemap", w.count), {
          "data-chart-warn": "neg_treemap",
        });
      }
    }
    if (tm.nodes.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "treemap";
    host.dataset.barCount = String(tm.nodes.length);
    body.appendChild(host);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      tooltip: {
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (p) {
          const d = p.data || {};
          return (d.parentLabel ? d.parentLabel + " › " : "") + (d.name || p.name) + ": " + (d.formatted || p.value);
        },
      },
      series: [
        {
          type: "treemap",
          roam: false,
          breadcrumb: { show: false },
          nodeClick: false,
          label: { show: true, formatter: "{b}" },
          itemStyle: { borderColor: variant.surface, borderWidth: 2, gapWidth: 2 },
          data: tm.nodes,
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      const d = params && params.data;
      if (!d || !Array.isArray(d.rows) || d.rows.length === 0 || !callbacks || !callbacks.onToggleSelection) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      const intrinsicRows = !d.parentLabel && !d.isOthers
        ? store.rowsForCategory(bIdx, catRef, d.name, false, null, tr(strings, "empty_value"))
        : d.rows;
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: intrinsicRows.length > 0 ? intrinsicRows : d.rows,
        label: d.parentLabel ? d.parentLabel + " › " + d.name : d.name,
        itemKey: (d.parentLabel || "") + "::" + d.name,
        additive,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_treemap"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderHeatmapWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const xBind = getBinding(widget, "x");
    const yBind = getBinding(widget, "y");
    const valBind = getBinding(widget, "value");
    if (!xBind || !xBind.field_id || !yBind || !yBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const xRef = store.colByFieldId.get(xBind.field_id);
    const yRef = store.colByFieldId.get(yBind.field_id);
    if (bIdx === undefined || !xRef || !yRef || !store.isAncestorOrSelf(xRef.blockIdx, bIdx) || !store.isAncestorOrSelf(yRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const valRef = valBind && valBind.field_id ? store.colByFieldId.get(valBind.field_id) : null;
    const valColIdx = valRef && valRef.blockIdx === bIdx ? valRef.colIdx : null;
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const hm = store.buildHeatmapData(bIdx, {
      activeRows,
      xDim: xRef,
      yDim: yRef,
      valColIdx,
      agg: cfg.agg || (valColIdx !== null ? "sum" : "count"),
      maxX: cfg.max_x || 30,
      maxY: cfg.max_y || 30,
      dateGranularity: cfg.date_granularity || "month",
      emptyLabel: tr(strings, "empty_value"),
    });
    if (!hm) return;
    for (const w of hm.warnings) {
      if (w.kind === "heatmap_capped") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_heatmap_capped", w.maxX, w.maxY), {
          "data-chart-warn": "heatmap_capped",
        });
      }
    }
    if (hm.cells.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "heatmap";
    host.dataset.barCount = String(hm.cells.length);
    body.appendChild(host);

    const mutedText = mixHex(variant.text, variant.surface, 0.35);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);
    const scaleColors = cfg.scale === "diverging"
      ? (variant.scales && variant.scales.diverging) || [variant.negative, variant.surface, variant.positive]
      : (variant.scales && variant.scales.sequential) || [variant.surface, variant.accent];

    const option = {
      animation: false,
      backgroundColor: "transparent",
      textStyle: { color: variant.text, fontFamily: "system-ui, -apple-system, sans-serif" },
      tooltip: {
        position: "top",
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (p) {
          const c = hm.cells[p.dataIndex];
          return c ? c.xLabel + " × " + c.yLabel + ": " + c.formatted : "";
        },
      },
      grid: { left: 12, right: 12, top: 12, bottom: 42, containLabel: true },
      xAxis: {
        type: "category",
        data: hm.xLabels,
        axisLabel: { color: mutedText, fontSize: 10, width: 70, overflow: "truncate" },
      },
      yAxis: {
        type: "category",
        data: hm.yLabels,
        axisLabel: { color: mutedText, fontSize: 10, width: 80, overflow: "truncate" },
      },
      visualMap: {
        min: hm.minVal,
        max: hm.maxVal === hm.minVal ? hm.minVal + 1 : hm.maxVal,
        orient: "horizontal",
        left: "center",
        bottom: 2,
        itemHeight: 110,
        itemWidth: 10,
        inRange: { color: scaleColors },
        textStyle: { color: mutedText, fontSize: 10 },
      },
      series: [
        {
          type: "heatmap",
          label: { show: hm.cells.length <= 64, fontSize: 10 },
          data: hm.cells.map(function (c) { return [c.xi, c.yi, c.value]; }),
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const c = hm.cells[params.dataIndex];
      if (!c || !callbacks || !callbacks.onToggleSelection || c.rows.length === 0) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: c.rows,
        label: c.xLabel + " × " + c.yLabel,
        itemKey: c.xKey + "::" + c.yKey,
        additive,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_heatmap"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  function renderFunnelWidget(ctx) {
    const { card, body, badgesEl, container, widget, store, selections, callbacks, strings, variant, darkMode } = ctx;
    const cfg = widget.config || {};
    const catBind = getBinding(widget, "category");
    const valBind = getBinding(widget, "value");
    if (!catBind || !catBind.field_id) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "select_category_field")));
      return;
    }
    const baseTid = resolveBaseTypeId(widget);
    const bIdx = baseTid ? store.blockByTypeId.get(baseTid) : undefined;
    const catRef = store.colByFieldId.get(catBind.field_id);
    if (bIdx === undefined || !catRef || !store.isAncestorOrSelf(catRef.blockIdx, bIdx)) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "waiting_block_data")));
      return;
    }
    const valRef = valBind && valBind.field_id ? store.colByFieldId.get(valBind.field_id) : null;
    const valColIdx = valRef && valRef.blockIdx === bIdx ? valRef.colIdx : null;
    const rowOpts = widgetRowOpts(cfg);
    const activeRows = store.getActiveRows(bIdx, selections, widget.id, rowOpts);
    const fn = store.buildFunnelData(bIdx, {
      activeRows,
      catDim: catRef,
      valColIdx,
      agg: cfg.agg || (valColIdx !== null ? "sum" : "count"),
      sort: cfg.sort || "value_desc",
      maxStages: cfg.max_stages || 8,
      emptyLabel: tr(strings, "empty_value"),
    });
    if (!fn) return;
    for (const w of fn.warnings) {
      if (w.kind === "neg_funnel") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_neg_funnel", w.count), {
          "data-chart-warn": "neg_funnel",
        });
      } else if (w.kind === "funnel_capped") {
        appendWidgetBadge(badgesEl, "ndv-formula-err-badge ndv-warn-badge", tr(strings, "warn_funnel_capped", w.shown, w.total), {
          "data-chart-warn": "funnel_capped",
        });
      }
    }
    if (fn.stages.length === 0) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "no_records_in_filter")));
      return;
    }
    const echartsLib = global.nestorECharts;
    if (!echartsLib || typeof echartsLib.init !== "function") {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      return;
    }
    const host = createEl("div", "ndv-echarts-host");
    host.dataset.chartType = "funnel";
    host.dataset.barCount = String(fn.stages.length);
    body.appendChild(host);
    const splitLineColor = mixHex(variant.surface, variant.text, darkMode ? 0.14 : 0.10);

    const option = {
      animation: false,
      color: variant.series,
      backgroundColor: "transparent",
      tooltip: {
        trigger: "item",
        backgroundColor: variant.surface,
        borderColor: splitLineColor,
        textStyle: { color: variant.text, fontSize: 12 },
        formatter: function (p) {
          const st = fn.stages[p.dataIndex];
          if (!st) return "";
          return st.label + ": " + st.formatted + "<br>" +
            tr(strings, "funnel_prev_pct", st.pctPrev) + " • " + tr(strings, "funnel_top_pct", st.pctTop);
        },
      },
      series: [
        {
          type: "funnel",
          left: "10%",
          right: "10%",
          top: 12,
          bottom: 12,
          sort: "none",
          gap: 3,
          label: {
            show: cfg.show_values !== false,
            position: "inside",
            color: "#ffffff",
            fontSize: 11,
            formatter: function (p) {
              const st = fn.stages[p.dataIndex];
              return st ? st.label + " (" + st.formatted + " · " + st.pctTop + "%)" : p.name;
            },
          },
          data: fn.stages.map(function (st, idx) {
            return {
              name: st.label,
              value: st.value,
              itemStyle: { color: variant.series[idx % variant.series.length] },
            };
          }),
        },
      ],
    };

    const chart = echartsLib.init(host, null, { renderer: "canvas" });
    applyChartOption(chart, option);
    if (card) card._nestorChart = chart;
    chart.on("click", function (params) {
      if (!widgetCanEmit(cfg)) return;
      if (!params || typeof params.dataIndex !== "number") return;
      const st = fn.stages[params.dataIndex];
      if (!st || !callbacks || !callbacks.onToggleSelection || st.rows.length === 0) return;
      const nativeEv = params.event && params.event.event;
      const additive = Boolean(nativeEv && (nativeEv.ctrlKey || nativeEv.metaKey));
      const intrinsicRows = store.rowsForCategory(bIdx, catRef, st.label, false, null, tr(strings, "empty_value"));
      callbacks.onToggleSelection(bIdx, {
        sheetId: store.snapshot.sheet_id || null,
        blockIdx: bIdx,
        rows: intrinsicRows.length > 0 ? intrinsicRows : st.rows,
        label: st.label,
        itemKey: st.label,
        additive,
        sourceWidgetId: widget.id,
        widgetTitle: widget.title || tr(strings, "w_funnel"),
      });
    });

    let ro = null;
    if (typeof ResizeObserver === "function") {
      ro = new ResizeObserver(function () { try { chart.resize(); } catch (_) {} });
      ro.observe(host);
    }
    trackChartInstance(container, chart, ro);
  }

  registerWidget("pivot_table", {
    defaultTitleKey: "w_pivot_table",
    needsECharts: false,
    render: renderPivotTableWidget,
  });
  registerWidget("treemap", {
    defaultTitleKey: "w_treemap",
    needsECharts: true,
    render: renderTreemapWidget,
  });
  registerWidget("heatmap", {
    defaultTitleKey: "w_heatmap",
    needsECharts: true,
    render: renderHeatmapWidget,
  });
  registerWidget("funnel", {
    defaultTitleKey: "w_funnel",
    needsECharts: true,
    render: renderFunnelWidget,
  });
  registerWidget("filter_list", {
    defaultTitleKey: "w_filter_list",
    needsECharts: false,
    isFilter: true,
    render: renderFilterListWidget,
  });
  registerWidget("filter_date", {
    defaultTitleKey: "w_filter_date",
    needsECharts: false,
    isFilter: true,
    render: renderFilterDateWidget,
  });
  registerWidget("filter_range", {
    defaultTitleKey: "w_filter_range",
    needsECharts: false,
    isFilter: true,
    render: renderFilterRangeWidget,
  });

  /* ===========================
   * Accessibility Decal Mode (D39) & ECharts Option Helper
   * =========================== */

  let decalEnabled = false;

  function isDecalEnabled() {
    return decalEnabled;
  }

  function setDecalEnabled(flag) {
    decalEnabled = Boolean(flag);
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.setAttribute("data-decal", decalEnabled ? "on" : "off");
    }
  }

  function applyChartOption(chart, option) {
    if (!chart || !option) return;
    if (decalEnabled) {
      option = Object.assign({}, option, {
        aria: { enabled: true, decal: { show: true } },
      });
    }
    chart.setOption(option);
  }

  function resolvePages(dashboard, strings) {
    const raw = dashboard && Array.isArray(dashboard.pages) ? dashboard.pages : [];
    if (raw.length > 0) {
      return raw.map(function (p, i) {
        return {
          id: String(p.id || ("page-" + (i + 1))),
          name: String(p.name || tr(strings || FALLBACK_STRINGS, "page_default_name", i + 1)),
        };
      });
    }
    return [{ id: "__default__", name: tr(strings || FALLBACK_STRINGS, "page_default_name", 1) }];
  }

  function widgetsForPage(dashboard, pageId, pages) {
    const all = Array.isArray(dashboard && dashboard.widgets) ? dashboard.widgets : [];
    const firstId = pages && pages.length > 0 ? pages[0].id : "__default__";
    const list = all.filter(function (w) {
      const pid = w.page_id || firstId;
      if (!dashboard.pages || dashboard.pages.length === 0) return true;
      return pid === pageId || (pageId === firstId && !pages.some(function (p) { return p.id === pid; }));
    });
    return list.slice().sort(function (a, b) {
      const ay = (a.layout && a.layout.y) || 0;
      const by = (b.layout && b.layout.y) || 0;
      if (ay !== by) return ay - by;
      const ax = (a.layout && a.layout.x) || 0;
      const bx = (b.layout && b.layout.x) || 0;
      return ax - bx;
    });
  }

  function substituteSafePlaceholders(rawText, store, dashboard) {
    const str = String(rawText || "");
    const sheetName = (store && store.snapshot && store.snapshot.sheet_name) || "";
    const docTitle = (store && store.snapshot && store.snapshot.doc_title) || (dashboard && dashboard.title) || "";
    const today = new Date().toISOString().slice(0, 10);
    return str
      .replace(/\{\{\s*sheet_name\s*\}\}/g, sheetName)
      .replace(/\{\{\s*doc_title\s*\}\}/g, docTitle)
      .replace(/\{\{\s*export_date\s*\}\}/g, today);
  }

  /* ===========================
   * Safe Editorial Blocks (D37 — zero innerHTML, zero URLs externas, 0 B ECharts)
   * =========================== */

  function renderEditorialTitleWidget(ctx) {
    const { body, widget, store, dashboard } = ctx;
    const cfg = widget.config || {};
    const wrap = createEl("div", "ndv-ed-title-wrap");
    wrap.style.textAlign = cfg.align === "center" || cfg.align === "right" ? cfg.align : "left";
    const lvl = cfg.level === "h2" || cfg.level === "h3" ? cfg.level : "h1";
    const heading = createEl(lvl, "ndv-ed-" + lvl, substituteSafePlaceholders(cfg.text || widget.title || "", store, dashboard));
    wrap.appendChild(heading);
    if (cfg.subtitle) {
      wrap.appendChild(createEl("div", "ndv-ed-subtitle", substituteSafePlaceholders(cfg.subtitle, store, dashboard)));
    }
    body.appendChild(wrap);
  }

  function renderEditorialTextWidget(ctx) {
    const { body, widget, store, dashboard } = ctx;
    const cfg = widget.config || {};
    const wrap = createEl("div", "ndv-ed-text");
    wrap.style.textAlign = cfg.align === "center" || cfg.align === "right" ? cfg.align : "left";
    const text = substituteSafePlaceholders(cfg.text || "", store, dashboard);
    const lines = text.split(/\r?\n/);
    for (let i = 0; i < lines.length; i += 1) {
      wrap.appendChild(createEl("p", "", lines[i]));
    }
    body.appendChild(wrap);
  }

  function renderEditorialDividerWidget(ctx) {
    const { body, widget, store, dashboard } = ctx;
    const cfg = widget.config || {};
    const lbl = substituteSafePlaceholders(cfg.label || "", store, dashboard).trim();
    const div = createEl("div", "ndv-ed-divider" + (lbl ? "" : " no-label"), lbl);
    body.appendChild(div);
  }

  function renderEditorialImageWidget(ctx) {
    const { body, widget, dashboard, strings } = ctx;
    const cfg = widget.config || {};
    const sha = String(cfg.asset_sha256 || "").trim();
    const assets = dashboard && Array.isArray(dashboard.assets) ? dashboard.assets : [];
    const asset = sha ? assets.find(function (a) { return a.sha256 === sha; }) : null;
    const allowedMime = asset && (asset.mime === "image/png" || asset.mime === "image/jpeg" || asset.mime === "image/webp");
    if (!asset || !allowedMime || !asset.data_base64) {
      body.appendChild(createEl("div", "ndv-muted", tr(strings, "editorial_image_empty")));
      return;
    }
    const wrap = createEl("div", "ndv-ed-img-wrap");
    const img = document.createElement("img");
    img.className = "ndv-ed-img";
    img.src = "data:" + asset.mime + ";base64," + asset.data_base64;
    img.alt = String(cfg.alt || widget.title || "");
    img.style.objectFit = cfg.object_fit === "cover" ? "cover" : "contain";
    wrap.appendChild(img);
    body.appendChild(wrap);
  }

  registerWidget("editorial_title", {
    defaultTitleKey: "w_editorial_title",
    needsECharts: false,
    isEditorial: true,
    render: renderEditorialTitleWidget,
  });
  registerWidget("editorial_text", {
    defaultTitleKey: "w_editorial_text",
    needsECharts: false,
    isEditorial: true,
    render: renderEditorialTextWidget,
  });
  registerWidget("editorial_divider", {
    defaultTitleKey: "w_editorial_divider",
    needsECharts: false,
    isEditorial: true,
    render: renderEditorialDividerWidget,
  });
  registerWidget("editorial_image", {
    defaultTitleKey: "w_editorial_image",
    needsECharts: false,
    isEditorial: true,
    render: renderEditorialImageWidget,
  });

  /* ===========================
   * Cross-Sheet Explicit Links Propagation (D41)
   * =========================== */

  function expandCrossSheetSelections(selections, dashboard, store) {
    const base = listActiveSelections(selections);
    if (!store || !store.isMultiSheet) return base;
    const links = dashboard && Array.isArray(dashboard.sheet_links) ? dashboard.sheet_links : [];
    if (links.length === 0 || base.length === 0) return base;

    const out = base.slice();
    const activeBySheet = new Set(base.map(function (e) { return e.sheetId; }).filter(Boolean));

    function propagateDirection(link, srcSheetId, srcTypeId, srcFieldId, dstSheetId, dstTypeId, dstFieldId) {
      if (!activeBySheet.has(srcSheetId)) return;
      const srcStore = store.forSheet(srcSheetId);
      const dstStore = store.forSheet(dstSheetId);
      if (!srcStore || !dstStore) return;
      const srcBIdx = srcStore.blockByTypeId.get(srcTypeId);
      const srcRef = srcStore.colByFieldId.get(srcFieldId);
      const dstBIdx = dstStore.blockByTypeId.get(dstTypeId);
      const dstRef = dstStore.colByFieldId.get(dstFieldId);
      if (srcBIdx === undefined || !srcRef || srcRef.blockIdx !== srcBIdx) return;
      if (dstBIdx === undefined || !dstRef || dstRef.blockIdx !== dstBIdx) return;
      const srcCol = srcStore.blocks[srcBIdx] && srcStore.blocks[srcBIdx].columns[srcRef.colIdx];
      const dstCol = dstStore.blocks[dstBIdx] && dstStore.blocks[dstBIdx].columns[dstRef.colIdx];
      if (!srcCol || !dstCol || srcCol.kind !== dstCol.kind) return;

      const srcRows = srcStore.getActiveRows(srcBIdx, base, null, { filterBySelectedChildren: true });
      const vals = new Set();
      for (let i = 0; i < srcRows.length; i += 1) {
        const raw = srcStore.getRawCellDisplay(srcBIdx, srcRef.colIdx, srcRows[i]);
        if (raw !== null && raw !== undefined && raw !== "") {
          vals.add(String(raw));
        }
      }
      const dstCount = (dstStore.blocks[dstBIdx] && dstStore.blocks[dstBIdx].row_count) || 0;
      const matched = [];
      for (let r = 0; r < dstCount; r += 1) {
        const raw = dstStore.getRawCellDisplay(dstBIdx, dstRef.colIdx, r);
        if (raw !== null && raw !== undefined && vals.has(String(raw))) {
          matched.push(r);
        }
      }
      out.push({
        sheetId: dstSheetId,
        blockIdx: dstBIdx,
        sourceWidgetId: "link:" + link.id + ":" + srcSheetId,
        widgetTitle: null,
        rows: matched,
        label: null,
        kind: "filter_widget",
        items: null,
        filterMeta: null,
      });
    }

    for (let i = 0; i < links.length; i += 1) {
      const lk = links[i];
      if (!lk || !lk.from_sheet_id || !lk.to_sheet_id || lk.from_sheet_id === lk.to_sheet_id) continue;
      if (activeBySheet.has(lk.from_sheet_id) && !activeBySheet.has(lk.to_sheet_id)) {
        propagateDirection(lk, lk.from_sheet_id, lk.from_type_id, lk.from_field_id, lk.to_sheet_id, lk.to_type_id, lk.to_field_id);
      } else if (activeBySheet.has(lk.to_sheet_id) && !activeBySheet.has(lk.from_sheet_id)) {
        propagateDirection(lk, lk.to_sheet_id, lk.to_type_id, lk.to_field_id, lk.from_sheet_id, lk.from_type_id, lk.from_field_id);
      } else if (activeBySheet.has(lk.from_sheet_id) && activeBySheet.has(lk.to_sheet_id)) {
        propagateDirection(lk, lk.from_sheet_id, lk.from_type_id, lk.from_field_id, lk.to_sheet_id, lk.to_type_id, lk.to_field_id);
        propagateDirection(lk, lk.to_sheet_id, lk.to_type_id, lk.to_field_id, lk.from_sheet_id, lk.from_type_id, lk.from_field_id);
      }
    }
    return out;
  }

  function renderDashboard(container, opts) {
    const dashboard = opts.dashboard || { grid_columns: 12, palette: DEFAULT_PALETTE, widgets: [] };
    const store = opts.store || null;
    const issues = Array.isArray(opts.issues) ? opts.issues : [];
    const selections = opts.selections || {};
    const expandedSet = opts.expandedSet || new Map();
    const isEditor = opts.mode === "editor";
    const selectedWidgetId = opts.selectedWidgetId || null;
    const callbacks = opts.callbacks || {};
    const strings = opts.strings || FALLBACK_STRINGS;
    const darkMode = isDarkModeActive();
    const palette = dashboard.palette && dashboard.palette.light && dashboard.palette.dark
      ? dashboard.palette
      : DEFAULT_PALETTE;
    const variant = getActivePaletteVariant(palette, darkMode);
    const isMultiSheet = Boolean(opts.isMultiSheet || (store && store.isMultiSheet));
    const sheetNameMap = opts.sheetNameMap instanceof Map ? opts.sheetNameMap : null;

    applyPaletteCssVars(palette, darkMode);
    disposeChartsIn(container);
    container.replaceChildren();

    // Standalone header (only in exported HTML)
    if (!isEditor && store) {
      const hdr = createEl("header", "ndv-header");
      const titleBox = createEl("div");
      const mainTitle =
        (dashboard.title && dashboard.title.trim()) ||
        store.snapshot.sheet_name ||
        "Dashboard";
      titleBox.appendChild(createEl("h1", "ndv-header-title", mainTitle));
      const sheetSub = store.isMultiSheet && store.sheetNames && store.sheetNames.size > 0
        ? Array.from(store.sheetNames.values()).join(", ")
        : store.snapshot.sheet_name;
      titleBox.appendChild(
        createEl(
          "div",
          "ndv-header-sub",
          (store.snapshot.doc_title ? store.snapshot.doc_title + " • " : "") + sheetSub
        )
      );
      hdr.appendChild(titleBox);

      const hdrActs = createEl("div", "ndv-header-actions");

      const decalBtn = createEl("button", "ndv-hdr-btn" + (decalEnabled ? " active" : ""), tr(strings, "btn_decal_toggle"));
      decalBtn.type = "button";
      decalBtn.dataset.action = "toggle-decal";
      decalBtn.title = tr(strings, "btn_decal_tooltip");
      decalBtn.addEventListener("click", function () {
        setDecalEnabled(!decalEnabled);
        if (callbacks.onDecalToggled) callbacks.onDecalToggled(decalEnabled);
        else if (callbacks.onThemeToggled) callbacks.onThemeToggled(isDarkModeActive());
      });
      hdrActs.appendChild(decalBtn);

      const printBtn = createEl("button", "ndv-hdr-btn", tr(strings, "btn_print_pdf"));
      printBtn.type = "button";
      printBtn.dataset.action = "print-pdf";
      printBtn.addEventListener("click", function () {
        if (typeof window !== "undefined" && typeof window.print === "function") {
          window.print();
        }
      });
      hdrActs.appendChild(printBtn);

      const themeBtn = createEl("button", "ndv-theme-btn", tr(strings, "theme_toggle"));
      themeBtn.type = "button";
      themeBtn.addEventListener("click", function () {
        const cur = isDarkModeActive();
        applyTheme(!cur);
        applyPaletteCssVars(palette, !cur);
        if (callbacks.onThemeToggled) {
          callbacks.onThemeToggled(!cur);
        }
      });
      hdrActs.appendChild(themeBtn);
      hdr.appendChild(hdrActs);
      container.appendChild(hdr);
    }

    const pages = resolvePages(dashboard, strings);
    const activePageId =
      opts.activePageId && pages.some(function (p) { return p.id === opts.activePageId; })
        ? opts.activePageId
        : pages[0].id;
    const printAllPages = Boolean(opts.printAllPages);

    if (!printAllPages && (pages.length > 1 || isEditor)) {
      const tabsBar = createEl("nav", "ndv-page-tabs");
      tabsBar.setAttribute("aria-label", "Pages");
      for (let pi = 0; pi < pages.length; pi += 1) {
        const pg = pages[pi];
        const tabBtn = createEl("button", "ndv-page-tab" + (pg.id === activePageId ? " active" : ""), pg.name);
        tabBtn.type = "button";
        tabBtn.dataset.pageId = pg.id;
        tabBtn.addEventListener("click", function () {
          if (callbacks.onSelectPage) callbacks.onSelectPage(pg.id);
        });
        if (isEditor) {
          tabBtn.addEventListener("dblclick", function () {
            if (callbacks.onRenamePage) callbacks.onRenamePage(pg.id);
          });
        }
        tabsBar.appendChild(tabBtn);
      }
      if (isEditor && callbacks.onAddPage) {
        const addPg = createEl("button", "ndv-page-ctrl", tr(strings, "btn_add_page"));
        addPg.type = "button";
        addPg.id = "btn-add-page";
        addPg.addEventListener("click", function () { callbacks.onAddPage(); });
        tabsBar.appendChild(addPg);
      }
      if (isEditor && callbacks.onDuplicatePage) {
        const dupPg = createEl("button", "ndv-page-ctrl", "⧉");
        dupPg.type = "button";
        dupPg.id = "btn-duplicate-page";
        dupPg.dataset.action = "duplicate-page";
        dupPg.title = tr(strings, "btn_duplicate_page");
        dupPg.addEventListener("click", function () { callbacks.onDuplicatePage(activePageId); });
        tabsBar.appendChild(dupPg);
      }
      if (isEditor && pages.length > 1 && callbacks.onReorderPage) {
        const activeIdx = pages.findIndex(function (p) { return p.id === activePageId; });
        const leftPg = createEl("button", "ndv-page-ctrl", "◀");
        leftPg.type = "button";
        leftPg.id = "btn-page-left";
        leftPg.dataset.action = "move-page-left";
        leftPg.title = tr(strings, "btn_page_move_left");
        leftPg.disabled = activeIdx <= 0;
        leftPg.addEventListener("click", function () { callbacks.onReorderPage(activePageId, -1); });
        tabsBar.appendChild(leftPg);

        const rightPg = createEl("button", "ndv-page-ctrl", "▶");
        rightPg.type = "button";
        rightPg.id = "btn-page-right";
        rightPg.dataset.action = "move-page-right";
        rightPg.title = tr(strings, "btn_page_move_right");
        rightPg.disabled = activeIdx < 0 || activeIdx >= pages.length - 1;
        rightPg.addEventListener("click", function () { callbacks.onReorderPage(activePageId, 1); });
        tabsBar.appendChild(rightPg);
      }
      if (isEditor && pages.length > 1 && callbacks.onDeletePage) {
        const delPg = createEl("button", "ndv-page-ctrl", tr(strings, "btn_delete_page"));
        delPg.type = "button";
        delPg.id = "btn-delete-page";
        delPg.addEventListener("click", function () { callbacks.onDeletePage(activePageId); });
        tabsBar.appendChild(delPg);
      }
      container.appendChild(tabsBar);
    }

    if (isMultiSheet) {
      const linkCnt = Array.isArray(dashboard.sheet_links) ? dashboard.sheet_links.length : 0;
      const noticeTxt = linkCnt > 0
        ? tr(strings, "sheet_links_active_notice", linkCnt)
        : tr(strings, "multi_sheet_filter_notice");
      const note = createEl("div", "ndv-multisheet-note", noticeTxt);
      note.dataset.multiSheetNotice = "true";
      container.appendChild(note);
    }

    // Active emitter filters breadcrumb bar (one chip per emitting component, combined with AND)
    const activeSelList = printAllPages
      ? listActiveSelections(selections)
      : filterSelectionsForPage(selections, activePageId, pages[0].id, dashboard);
    const crumbBar = createEl("div", "ndv-breadcrumb" + (activeSelList.length === 0 ? " empty" : ""));
    if (activeSelList.length === 0) {
      crumbBar.textContent = tr(strings, "filter_hint");
    } else if (store) {
      crumbBar.appendChild(createEl("span", "ndv-muted", tr(strings, "filtered_by")));
      const sameBlockCounts = new Map();
      for (const entry of activeSelList) {
        const k = (entry.sheetId || "") + ":" + entry.blockIdx;
        sameBlockCounts.set(k, (sameBlockCounts.get(k) || 0) + 1);
      }
      for (const entry of activeSelList) {
        const bIdx = entry.blockIdx;
        const entryStore = store.isMultiSheet ? store.forSheet(entry.sheetId) : store;
        const blk = entryStore && entryStore.blocks ? entryStore.blocks[bIdx] : null;
        const lbl =
          entry.label !== null && entry.label !== undefined
            ? entry.label
            : entry.rowIdx !== undefined && entryStore
              ? entryStore.getRowLabel(bIdx, entry.rowIdx)
              : tr(strings, "records_short", entry.rows.length);
        const multiOnBlock = (sameBlockCounts.get((entry.sheetId || "") + ":" + bIdx) || 0) > 1;
        const sheetTag = isMultiSheet && entryStore && entryStore.snapshot && entryStore.snapshot.sheet_name
          ? "[" + entryStore.snapshot.sheet_name + "] "
          : "";
        const prefix =
          sheetTag +
          (blk ? blk.name : "#") +
          (multiOnBlock && entry.widgetTitle ? " · " + entry.widgetTitle : "");
        const chip = createEl("span", "ndv-crumb-chip");
        chip.dataset.blockIdx = String(bIdx);
        if (entry.sheetId) chip.dataset.sheetId = entry.sheetId;
        if (entry.sourceWidgetId) chip.dataset.sourceWidgetId = entry.sourceWidgetId;
        chip.appendChild(createEl("span", "", prefix + ": " + lbl));
        const xBtn = createEl("button", "ndv-crumb-close", "×");
        xBtn.type = "button";
        xBtn.title = tr(strings, "clear_filter_level");
        xBtn.addEventListener("click", function () {
          if (callbacks.onRemoveSelection) {
            callbacks.onRemoveSelection(entry);
          } else if (callbacks.onClearSelectionLevel) {
            callbacks.onClearSelectionLevel(bIdx);
          }
        });
        chip.appendChild(xBtn);
        crumbBar.appendChild(chip);
      }
      const clearBtn = createEl("button", "ndv-crumb-clear", tr(strings, "clear_all_filters"));
      clearBtn.type = "button";
      clearBtn.addEventListener("click", function () {
        if (callbacks.onClearAllSelections) callbacks.onClearAllSelections();
      });
      crumbBar.appendChild(clearBtn);
    }
    container.appendChild(crumbBar);

    // 12-column widget grid (lazy: somente a página ativa, ou todas as páginas em printAllPages)
    const colsCount = dashboard.grid_columns || 12;
    const pagesToRender = printAllPages
      ? pages
      : [pages.find(function (p) { return p.id === activePageId; }) || pages[0]];

    const issuesByWidget = new Map();
    for (const iss of issues) {
      if (!issuesByWidget.has(iss.widget_id)) issuesByWidget.set(iss.widget_id, []);
      issuesByWidget.get(iss.widget_id).push(iss);
    }

    let firstGrid = null;
    const pendingRenders = [];

    for (const pg of pagesToRender) {
      const pageWrap = printAllPages ? createEl("div", "ndv-print-page") : container;
      if (printAllPages) {
        if (pages.length > 1) {
          pageWrap.appendChild(createEl("div", "ndv-print-page-title", pg.name));
        }
        container.appendChild(pageWrap);
      }
      const grid = createEl("div", "ndv-grid");
      grid.style.setProperty("--ndv-cols", String(colsCount));
      grid.dataset.pageId = pg.id;
      if (!firstGrid) firstGrid = grid;
      const widgets = widgetsForPage(dashboard, pg.id, pages);

      if (widgets.length === 0) {
        grid.appendChild(
          createEl(
            "div",
            "ndv-empty-state",
            isEditor ? tr(strings, "empty_dashboard_editor") : tr(strings, "empty_dashboard_readonly")
          )
        );
        pageWrap.appendChild(grid);
        continue;
      }

      pageWrap.appendChild(grid);

      for (const widget of widgets) {
        const spec = getWidgetSpec(widget.widget_type);
        const card = createEl(
          "section",
          "ndv-widget" +
            (spec && spec.isEditorial ? " ndv-editorial-clean" : "") +
            (isEditor ? " editable" : "") +
            (isEditor && selectedWidgetId === widget.id ? " selected" : "")
        );
        card.dataset.widgetId = widget.id;
        const rect = widget.layout || { x: 0, y: 0, w: 4, h: 3 };
        card.style.gridColumn = (rect.x + 1) + " / span " + Math.max(1, rect.w);
        card.style.gridRow = (rect.y + 1) + " / span " + Math.max(1, rect.h);

        if (isEditor) {
          card.addEventListener("pointerdown", function () {
            if (callbacks.onSelectWidget) callbacks.onSelectWidget(widget.id);
          });
        }

        const head = createEl("div", "ndv-widget-head");
        const defaultTitle = spec && spec.defaultTitleKey
          ? tr(strings, spec.defaultTitleKey)
          : widget.widget_type || tr(strings, "unknown_component");
        head.appendChild(createEl("div", "ndv-widget-title", widget.title || defaultTitle));

        const filterByChildren = Boolean(widget.config && widget.config.filter_by_selected_children);
        if (!filterByChildren && spec && !spec.isEditorial && !spec.isFilter) {
          const metaEl = createEl("span", "ndv-widget-meta", tr(strings, "filter_criterion_default"));
          metaEl.dataset.filterDirection = "default";
          head.appendChild(metaEl);
        }

        if (spec) {
          const acts = createEl("div", "ndv-widget-actions");
          acts.addEventListener("pointerdown", function (ev) { ev.stopPropagation(); });
          if (spec.needsECharts || (widget.widget_type === "gauge_bullet" && widget.config && widget.config.variant === "gauge")) {
            const pngBtn = createEl("button", "ndv-act-btn", "PNG");
            pngBtn.type = "button";
            pngBtn.dataset.action = "png";
            pngBtn.title = tr(strings, "btn_export_png");
            pngBtn.addEventListener("click", function (ev) {
              ev.stopPropagation();
              const ch = card._nestorChart;
              if (!ch || typeof ch.getDataURL !== "function") return;
              try {
                const url = ch.getDataURL({
                  type: "png",
                  pixelRatio: 2,
                  backgroundColor: variant.surface,
                });
                const a = document.createElement("a");
                a.href = url;
                const slug = String(widget.title || widget.widget_type || "chart")
                  .toLowerCase()
                  .replace(/[^a-z0-9]+/g, "-")
                  .replace(/^-|-$/g, "");
                a.download = (slug || "chart") + ".png";
                document.body.appendChild(a);
                a.click();
                document.body.removeChild(a);
              } catch (_) {}
            });
            acts.appendChild(pngBtn);
          }
          if (!spec.isEditorial) {
            const fsBtn = createEl("button", "ndv-act-btn", "⤢");
            fsBtn.type = "button";
            fsBtn.dataset.action = "fullscreen";
            fsBtn.title = tr(strings, "btn_fullscreen");
            fsBtn.addEventListener("click", function (ev) {
              ev.stopPropagation();
              const entering = !card.classList.contains("ndv-fullscreen");
              card.classList.toggle("ndv-fullscreen", entering);
              fsBtn.textContent = entering ? "×" : "⤢";
              fsBtn.title = entering ? tr(strings, "btn_exit_fullscreen") : tr(strings, "btn_fullscreen");
              let bd = document.querySelector(".ndv-fullscreen-backdrop");
              if (entering) {
                if (!bd) {
                  bd = createEl("div", "ndv-fullscreen-backdrop");
                  bd.addEventListener("click", function () { fsBtn.click(); });
                  document.body.appendChild(bd);
                }
              } else if (bd) {
                bd.remove();
              }
              if (card._nestorChart && typeof card._nestorChart.resize === "function") {
                setTimeout(function () {
                  try { card._nestorChart.resize(); } catch (_) {}
                }, 30);
              }
            });
            acts.appendChild(fsBtn);
          }
          head.appendChild(acts);
        }

        if (isEditor && callbacks.onStartDrag) {
          head.addEventListener("pointerdown", function (ev) {
            if (ev.button !== 0) return;
            callbacks.onStartDrag(widget.id, ev, grid, card);
          });
        }
        if (!spec || !spec.isEditorial || isEditor || widget.title) {
          card.appendChild(head);
        }

        const badgesEl = createEl("div", "ndv-widget-badges hidden");
        const widgetSheetId =
          Array.isArray(widget.bindings)
            ? (widget.bindings.find(function (b) { return Boolean(b.sheet_id); }) || {}).sheet_id || null
            : null;
        if (isMultiSheet && widgetSheetId) {
          const sName =
            (store && store.sheetNames && store.sheetNames.get(widgetSheetId)) ||
            (sheetNameMap && sheetNameMap.get(widgetSheetId)) ||
            null;
          if (sName) {
            appendWidgetBadge(
              badgesEl,
              "ndv-sheet-badge",
              tr(strings, "source_sheet_prefix", sName),
              { "data-source-sheet-id": widgetSheetId }
            );
          }
        }
        if (filterByChildren && spec && !spec.isEditorial && !spec.isFilter) {
          appendWidgetBadge(
            badgesEl,
            "ndv-filter-dir-badge",
            tr(strings, "filter_criterion_children"),
            {
              "data-filter-direction": "children",
              title: tr(strings, "prop_filter_by_selected_children_tip"),
            }
          );
        }
        card.appendChild(badgesEl);

        const body = createEl("div", "ndv-widget-body");
        card.appendChild(body);

        if (isEditor && callbacks.onStartResize) {
          const handle = createEl("div", "ndv-resize-handle");
          handle.title = tr(strings, "resize_hint");
          handle.addEventListener("pointerdown", function (ev) {
            if (ev.button !== 0) return;
            ev.stopPropagation();
            callbacks.onStartResize(widget.id, ev, grid, card);
          });
          card.appendChild(handle);
        }

        grid.appendChild(card);
        pendingRenders.push({ widget, spec, card, body, badgesEl, widgetSheetId, pageId: pg.id });
      }
    }

    const effectiveByPage = new Map();
    function getEffectiveForPage(pid) {
      if (!effectiveByPage.has(pid)) {
        const pgSels = filterSelectionsForPage(selections, pid, pages[0].id, dashboard);
        effectiveByPage.set(pid, expandCrossSheetSelections(pgSels, dashboard, store));
      }
      return effectiveByPage.get(pid);
    }

    // Renderiza os componentes DEPOIS que os cards já estão no DOM real (dimensões reais para ECharts).
    for (const item of pendingRenders) {
      const wIssues = issuesByWidget.get(item.widget.id) || [];
      const widgetStore =
        store && store.isMultiSheet
          ? store.forSheet(item.widgetSheetId)
          : store;
      const pageEffectiveSelections = getEffectiveForPage(item.pageId);
      const pageCallbacks = Object.assign({}, callbacks, {
        onToggleSelection: callbacks.onToggleSelection
          ? function (bIdx, entry) {
              const stamped = Object.assign(
                { pageId: item.pageId, scope: "page" },
                entry || {}
              );
              if (!stamped.pageId) stamped.pageId = item.pageId;
              callbacks.onToggleSelection(bIdx, stamped);
            }
          : undefined,
        onSetFilterSelection: callbacks.onSetFilterSelection
          ? function (entry) {
              const stamped = Object.assign(
                {
                  pageId: item.pageId,
                  scope: (item.widget.config && item.widget.config.scope) || "page",
                },
                entry || {}
              );
              if (!stamped.pageId) stamped.pageId = item.pageId;
              callbacks.onSetFilterSelection(stamped);
            }
          : undefined,
      });
      if (wIssues.length > 0) {
        renderDegraded(item.body, wIssues, strings);
      } else if (item.spec && item.spec.isEditorial) {
        item.spec.render({
          card: item.card,
          body: item.body,
          badgesEl: item.badgesEl,
          container,
          dashboard,
          widget: item.widget,
          store: widgetStore || store,
          selections: pageEffectiveSelections,
          expandedSet,
          callbacks: pageCallbacks,
          strings,
          palette,
          variant,
          darkMode,
          pageId: item.pageId,
        });
      } else if (!widgetStore) {
        item.body.appendChild(createEl("div", "ndv-muted", tr(strings, "loading_data")));
      } else if (item.spec && typeof item.spec.render === "function") {
        item.spec.render({
          card: item.card,
          body: item.body,
          badgesEl: item.badgesEl,
          container,
          dashboard,
          widget: item.widget,
          store: widgetStore,
          selections: pageEffectiveSelections,
          expandedSet,
          callbacks: pageCallbacks,
          strings,
          palette,
          variant,
          darkMode,
          pageId: item.pageId,
        });
      } else {
        item.body.appendChild(
          createEl(
            "div",
            "ndv-degraded",
            tr(strings, "unknown_component") + (item.widget.widget_type ? " (" + item.widget.widget_type + ")" : "")
          )
        );
      }
    }

    return firstGrid;
  }

  /* ===========================
   * Standalone Exported HTML Boot
   * =========================== */

  async function decompressBase64GzipText(b64, strings) {
    const bin = atob(b64.trim());
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      bytes[i] = bin.charCodeAt(i);
    }
    if (typeof DecompressionStream !== "function") {
      throw new Error(tr(strings, "err_no_decompression"));
    }
    const ds = new DecompressionStream("gzip");
    const stream = new Blob([bytes]).stream().pipeThrough(ds);
    return new Response(stream).text();
  }

  async function decompressBase64Gzip(b64, strings) {
    const text = await decompressBase64GzipText(b64, strings);
    return JSON.parse(text);
  }

  async function bootStandalone() {
    const root = document.getElementById("nestor-dashboard-root");
    const defEl = document.getElementById("nestor-dashboard-def");
    const dataEl = document.getElementById("nestor-data");
    const i18nEl = document.getElementById("nestor-dashboard-i18n");
    if (!root || !defEl || !dataEl) return;

    let strings = FALLBACK_STRINGS;
    if (i18nEl && i18nEl.textContent) {
      try {
        strings = Object.assign({}, FALLBACK_STRINGS, JSON.parse(i18nEl.textContent));
      } catch (_) {}
    }

    try {
      const dashboard = JSON.parse(defEl.textContent || "{}");
      const echartsEl = document.getElementById("nestor-chart-bundle");
      if (
        echartsEl &&
        echartsEl.type === "application/octet-stream" &&
        echartsEl.textContent &&
        !global.nestorECharts
      ) {
        const echartsCode = await decompressBase64GzipText(echartsEl.textContent, strings);
        const sc = document.createElement("script");
        sc.textContent = echartsCode;
        document.head.appendChild(sc);
      }
      const snapshot = await decompressBase64Gzip(dataEl.textContent || "", strings);
      const store = createStore(snapshot);
      let selections = seedInitialFilterSelections(dashboard, store, strings);
      const pages = resolvePages(dashboard, strings);
      let activePageId = pages[0].id;
      let printingAll = false;
      const expandedSet = new Map();

      function redraw() {
        renderDashboard(root, {
          dashboard,
          store,
          issues: [],
          selections,
          expandedSet,
          activePageId,
          printAllPages: printingAll,
          strings,
          mode: "standalone",
          callbacks: {
            onSelectPage: function (pid) {
              activePageId = pid;
              redraw();
            },
            onDecalToggled: function () {
              redraw();
            },
            onToggleSelection: function (bIdx, entry) {
              selections = toggleEmitterSelection(
                selections,
                Object.assign({ blockIdx: bIdx }, entry)
              );
              redraw();
            },
            onSetFilterSelection: function (entry) {
              selections = setFilterWidgetSelection(selections, entry);
              redraw();
            },
            onRemoveSelection: function (entry) {
              selections = removeEmitterSelection(
                selections,
                entry.sourceWidgetId,
                entry.blockIdx,
                entry.sheetId
              );
              redraw();
            },
            onClearSelectionLevel: function (bIdx) {
              selections = removeEmitterSelection(selections, null, bIdx, null);
              redraw();
            },
            onClearAllSelections: function () {
              selections = createSelectionState();
              redraw();
            },
            onToggleExpand: function (key, nextVal) {
              expandedSet.set(key, nextVal);
              redraw();
            },
            onThemeToggled: function () {
              redraw();
            },
          },
        });
      }

      if (typeof window !== "undefined") {
        let savedDarkForPrint = null;
        function enterPrintMode() {
          if (printingAll && savedDarkForPrint !== null) return;
          savedDarkForPrint = isDarkModeActive();
          printingAll = true;
          if (savedDarkForPrint) {
            applyTheme(false);
          }
          redraw();
        }
        function exitPrintMode() {
          if (!printingAll && savedDarkForPrint === null) return;
          printingAll = false;
          if (savedDarkForPrint) {
            applyTheme(true);
          }
          savedDarkForPrint = null;
          redraw();
        }
        window.addEventListener("beforeprint", enterPrintMode);
        window.addEventListener("afterprint", exitPrintMode);
        if (typeof window.matchMedia === "function") {
          const mql = window.matchMedia("print");
          const onMql = function (ev) {
            if (ev.matches) enterPrintMode();
            else exitPrintMode();
          };
          if (typeof mql.addEventListener === "function") mql.addEventListener("change", onMql);
          else if (typeof mql.addListener === "function") mql.addListener(onMql);
        }
      }

      redraw();
    } catch (err) {
      root.replaceChildren(
        createEl(
          "div",
          "ndv-degraded",
          tr(strings, "err_load_exported", err && err.message ? err.message : String(err))
        )
      );
    }
  }

  function renderContextSummary(container, ctx) {
    if (!container) return;
    container.replaceChildren();
    const card = createEl("section", "dash-card");
    card.appendChild(createEl("h2", "dash-card-title", ctx.sheet_name || "Dashboard"));
    card.appendChild(
      createEl(
        "p",
        "dash-muted",
        (ctx.doc_title ? ctx.doc_title + " — " : "") + "Conectado ao Nestor"
      )
    );
    container.appendChild(card);
  }

  const api = {
    version: 4,
    DEFAULT_PALETTE,
    applyTheme,
    applyPaletteCssVars,
    getActivePaletteVariant,
    resolveColorRole,
    resolveColorBinding,
    normalizeHexColor,
    wcagContrastRatio,
    checkPaletteContrast,
    registerWidget,
    getWidgetSpec,
    listWidgetSpecs,
    getBinding,
    getBindings,
    createSelectionState,
    listActiveSelections,
    filterSelectionsForPage,
    toggleEmitterSelection,
    setFilterWidgetSelection,
    removeEmitterSelection,
    seedInitialFilterSelections,
    evalFilterWidgetRows,
    isSameSelection,
    createStore,
    renderDashboard,
    renderContextSummary,
    bootStandalone,
    bigIntToCanonicalDecimal,
    divideRoundedDecimal,
    formatNumberDisplay,
    formatEpochDays,
    isoWeekOfEpochDays,
    dateBucketKey,
    formatDateBucketLabel,
    evaluateConditionalFormat,
    isDecalEnabled,
    setDecalEnabled,
    resolvePages,
    substituteSafePlaceholders,
    expandCrossSheetSelections,
  };

  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  }
  if (global) {
    global.NestorDashboardViewer = api;
  }
})(typeof window !== "undefined" ? window : globalThis);
