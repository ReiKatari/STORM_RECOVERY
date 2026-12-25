/* STORM RECOVERY - STORM AURORA FLUID Frontend Controller */
(function () {
  "use strict";

  const THEMES = [
    { id: "midnight", name: "MIDNIGHT", swatch: "#141026", bg: "#0d0b18", bg2: "#141026", surface: "rgba(24,19,44,0.90)", text: "#f8fafc", muted: "#b5a9d8" },
    { id: "night", name: "NIGHT", swatch: "#0a0d14", bg: "#040508", bg2: "#0a0d14", surface: "rgba(16,20,30,0.92)", text: "#eef2fa", muted: "#9aa7c2" },
    { id: "dark", name: "DARK", swatch: "#191c22", bg: "#111318", bg2: "#191c22", surface: "rgba(26,29,36,0.92)", text: "#f4f4f6", muted: "#a1a7b3" },
    { id: "day", name: "DAY", swatch: "#f4f6fb", bg: "#f4f6fb", bg2: "#e9eef7", surface: "rgba(255,255,255,0.94)", text: "#111827", muted: "#4b5565" },
    { id: "fantasy", name: "FANTASY", swatch: "#1a1530", bg: "#0e1324", bg2: "#1a1530", surface: "rgba(29,24,52,0.92)", text: "#fef9c3", muted: "#cbb8de" },
    { id: "cyberpunk", name: "CYBERPUNK", swatch: "#151026", bg: "#0b0a10", bg2: "#151026", surface: "rgba(22,14,38,0.92)", text: "#f8fafc", muted: "#7dd3fc" },
    { id: "warhammer", name: "WARHAMMER 40K", swatch: "#191410", bg: "#0c0a08", bg2: "#191410", surface: "rgba(32,26,22,0.94)", text: "#fef3c7", muted: "#bda98c" },
    { id: "elemental", name: "ELEMENTAL", swatch: "#102028", bg: "#091318", bg2: "#102028", surface: "rgba(16,33,42,0.92)", text: "#effafd", muted: "#8fc1cf" },
    { id: "storm", name: "STORM", swatch: "#101936", bg: "#070b1a", bg2: "#101936", surface: "rgba(16,27,56,0.90)", text: "#f1f5ff", muted: "#9eb4e4" }
  ];
  const ACCENTS = ["#8B5CF6", "#06B6D4", "#3B82F6", "#6366F1", "#14B8A6", "#10B981", "#84CC16", "#F59E0B", "#F97316", "#EF4444", "#F43F5E", "#EC4899", "#E2E8F0"];
  const FONTS = ["Century Gothic", "Inter", "Plus Jakarta Sans", "Geist", "Manrope", "Outfit", "Montserrat", "Rubik", "Rajdhani", "JetBrains Mono", "Cascadia Code"];
  const FONT_LABELS = { Inter: "Inter Variable", Geist: "Geist Sans" };
  const SCALES = ["auto", "75%", "85%", "100%", "115%", "125%", "150%", "175%", "200%"];

  const appState = {
    backend: null,
    selectedDriveId: "C:",
    scanMode: "trim_rescue",
    activeTab: "drives",
    settingsTab: "appearance",
    treeFilter: { type: "all", value: "all" },
    sortBy: "health",
    sortDir: "desc",
    results: [],
    totalResults: 0,
    selectedIds: new Set(),
    activePreviewId: null,
    activePreviewData: null,
    pvTab: "preview",
    catalog: [],
    speedHistory: [],
    lastRecoveryDir: "",
    updateInfo: null,
    updateMirror: "storm",
    pendingSameDrive: null,
    hoverPreview: null,
    chartIdleAnim: false
  };

  function post(cmd, payload = {}) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify({ cmd, payload }));
    }
  }

  function esc(s) {
    return String(s ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }

  function detectOsLangFromState() {
    if (appState.backend && appState.backend.os_language) return appState.backend.os_language;
    const nav = (navigator.language || "en").toLowerCase();
    if (nav.startsWith("pt")) return "pt-BR";
    const match = (window.STORM_LANGS || []).find((l) => nav.startsWith(l.code.toLowerCase()));
    return match ? match.code : "en";
  }

  function effectiveLang() {
    const raw = (appState.backend && appState.backend.settings && appState.backend.settings.language) || "auto";
    if (raw === "auto") return detectOsLangFromState();
    return raw;
  }

  function t(key) {
    const lang = effectiveLang();
    const dict = (window.STORM_I18N && window.STORM_I18N[lang]) || {};
    const en = (window.STORM_I18N && window.STORM_I18N.en) || {};
    return dict[key] || en[key] || key;
  }

  function fmtBytes(b) {
    const n = Number(b) || 0;
    if (n < 1024) return `${n} B`;
    if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
    if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
    if (n < 1099511627776) return `${(n / 1073741824).toFixed(1)} GB`;
    return `${(n / 1099511627776).toFixed(2)} TB`;
  }

  function fmtDate(iso) {
    if (!iso) return "-";
    const d = new Date(iso);
    if (isNaN(d.getTime())) return "-";
    const lang = effectiveLang();
    if (["ru", "be", "uk", "de"].includes(lang)) {
      const p = (x) => String(x).padStart(2, "0");
      return `${p(d.getDate())}.${p(d.getMonth() + 1)}.${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}`;
    }
    try {
      return new Intl.DateTimeFormat(lang, { year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" }).format(d);
    } catch {
      return d.toISOString().slice(0, 16).replace("T", " ");
    }
  }

  function hexToRgb(hex) {
    const c = (hex || "#8B5CF6").replace("#", "");
    if (c.length !== 6) return "139,92,246";
    return `${parseInt(c.slice(0, 2), 16)},${parseInt(c.slice(2, 4), 16)},${parseInt(c.slice(4, 6), 16)}`;
  }

  function accentFg(hex) {
    return (hex || "").toUpperCase() === "#E2E8F0" ? "#0f172a" : "#ffffff";
  }

  function applyStyling() {
    const s = (appState.backend && appState.backend.settings) || { theme: "midnight", accent: "#8B5CF6", font: "Century Gothic", scale: "auto", language: "auto" };
    const thId = (s.theme || "midnight").toLowerCase();
    document.body.className = `theme-${thId}` + (s.sidebar_collapsed ? " sidebar-collapsed" : "");
    document.documentElement.style.setProperty("--accent", s.accent || "#8B5CF6");
    document.documentElement.style.setProperty("--accent-rgb", hexToRgb(s.accent || "#8B5CF6"));
    document.documentElement.style.setProperty("--accent-fg", accentFg(s.accent || "#8B5CF6"));
    const fam = s.font || "Century Gothic";
    document.documentElement.style.setProperty("--font-sans", `"${fam}", "Century Gothic", "Inter", system-ui, sans-serif`);
    document.body.style.fontFamily = `var(--font-sans)`;

    const sc = s.scale || "auto";
    let zoom = 1;
    if (sc !== "auto") {
      zoom = Math.max(0.75, Math.min(2.0, parseInt(sc, 10) / 100 || 1));
    }
    document.documentElement.style.fontSize = `${(14 * zoom).toFixed(2)}px`;
    document.documentElement.style.setProperty("--storm-ui-scale", String(zoom));

    const lang = effectiveLang();
    const meta = (window.STORM_LANGS || []).find((l) => l.code === lang) || { rtl: false };
    document.documentElement.lang = lang;
    document.documentElement.dir = meta.rtl ? "rtl" : "ltr";

    applyTranslations();
    applyAppearancePreview();
  }

  function applyTranslations() {
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      el.textContent = t(el.dataset.i18n);
    });
    document.querySelectorAll("[data-i18n-title]").forEach((el) => {
      el.title = t(el.dataset.i18nTitle);
    });
    document.querySelectorAll("[data-i18n-ph]").forEach((el) => {
      el.placeholder = t(el.dataset.i18nPh);
    });
    if (appState.activeTab === "guide" && window.STORM_GUIDE) {
      window.STORM_GUIDE.render(document.getElementById("guideViewRoot"), { t, esc, openSettings, switchTab });
    }
  }

  function toast(kind, text) {
    const root = document.getElementById("toastRoot");
    if (!root) return;
    const div = document.createElement("div");
    div.className = `toast ${kind || "info"}`;
    div.textContent = text;
    root.appendChild(div);
    setTimeout(() => div.remove(), 3800);
  }

  function switchTab(tab) {
    appState.activeTab = tab;
    document.querySelectorAll(".nav-pill").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
    document.querySelectorAll(".tab-view").forEach((s) => s.classList.toggle("active", s.id === "tab" + tab.charAt(0).toUpperCase() + tab.slice(1)));
    if (tab === "guide" && window.STORM_GUIDE) {
      window.STORM_GUIDE.render(document.getElementById("guideViewRoot"), { t, esc, openSettings, switchTab });
    }
    if (tab === "drives") drawChart();
    if (tab === "files") {
      renderFilesTree();
      queryFiles();
    }
    if (tab === "formats") renderCatalog();
  }

  function renderDrives() {
    const b = appState.backend;
    if (!b) return;
    const elev = document.getElementById("elevBanner");
    const elevBtn = document.getElementById("btnElevateAdmin");
    const tbElev = document.getElementById("btnTbElevate");
    if (b.is_elevated) {
      elev.classList.add("elevated");
      document.getElementById("elevBannerTitle").textContent = t("elev_ok_t");
      document.getElementById("elevBannerDesc").textContent = t("elev_ok_d");
      elevBtn.classList.add("hidden");
      tbElev.classList.add("hidden");
    } else {
      elev.classList.remove("elevated");
      document.getElementById("elevBannerTitle").textContent = t("elev_warn_t");
      document.getElementById("elevBannerDesc").textContent = t("elev_warn_d");
      elevBtn.classList.remove("hidden");
      tbElev.classList.remove("hidden");
    }

    const drives = b.drives || [];
    if (!drives.find((d) => d.id === appState.selectedDriveId) && drives.length) {
      appState.selectedDriveId = drives[0].id;
    }

    const grid = document.getElementById("driveGrid");
    const side = document.getElementById("sideDrivesList");
    grid.innerHTML = drives.map((d) => {
      const sel = d.id === appState.selectedDriveId ? "selected" : "";
      const pct = d.total_bytes > 0 ? Math.min(100, Math.round((d.used_bytes * 100) / d.total_bytes)) : 0;
      const trimBadge = d.disable_delete_notify === 0
        ? `<span class="sr-badge trim-on">TRIM = 0</span>`
        : d.disable_delete_notify === 1
          ? `<span class="sr-badge trim-off">TRIM = 1</span>`
          : "";
      const busBadge = d.is_nvme ? `<span class="sr-badge nvme">NVMe SSD</span>` : d.is_ssd ? `<span class="sr-badge nvme">SSD</span>` : d.is_image_file ? `<span class="sr-badge refs">IMAGE</span>` : `<span class="sr-badge">${esc(d.bus_type)}</span>`;
      const fsCls = d.file_system === "ReFS" ? "refs" : "";
      const vssBadge = d.vss_count > 0 ? `<span class="sr-badge vss">VSS: ${d.vss_count}</span>` : "";
      return `<div class="sr-drive-card ${sel}" data-drv="${esc(d.id)}">
        <div class="sr-drive-head">
          <div class="sr-drive-title">
            <div class="sr-drive-letter">${esc(d.is_image_file ? "IMG" : d.id)}</div>
            <div style="min-width:0">
              <div class="sr-drive-name">${esc(d.label || d.id)}</div>
            </div>
          </div>
          <span class="sr-badge ${fsCls}">${esc(d.file_system)}</span>
        </div>
        <div class="sr-drive-model">${esc(d.physical_model || d.drive_type)}</div>
        <div class="sr-badges">${busBadge}${trimBadge}${vssBadge}</div>
        <div class="sr-bar"><div class="sr-bar-fill" style="width:${pct}%"></div></div>
        <div class="sr-drive-cap tabular"><span>${fmtBytes(d.used_bytes)} / ${fmtBytes(d.total_bytes)}</span><span>${pct}%</span></div>
      </div>`;
    }).join("");

    side.innerHTML = drives.slice(0, 10).map((d) => {
      const act = d.id === appState.selectedDriveId ? "active" : "";
      const tag = d.is_nvme ? "NVMe" : d.file_system;
      return `<div class="sr-side-drv ${act}" data-drv="${esc(d.id)}">
        <div class="sr-side-drv-top"><span>${esc(d.id)} ${esc(d.label || "")}</span><span style="color:var(--ico-cyan)">${esc(tag)}</span></div>
        <div class="sr-side-drv-sub">${esc(d.file_system)} - ${d.disable_delete_notify === 0 ? "TRIM = 0" : d.disable_delete_notify === 1 ? "TRIM = 1" : fmtBytes(d.total_bytes)}</div>
      </div>`;
    }).join("");

    document.querySelectorAll("[data-drv]").forEach((el) => {
      el.onclick = () => {
        appState.selectedDriveId = el.dataset.drv;
        renderDrives();
        updateStatusBar();
      };
    });

    const sel = drives.find((d) => d.id === appState.selectedDriveId);
    if (sel) {
      document.getElementById("sideSelDrive").textContent = sel.id;
      document.getElementById("sideTrimState").textContent = sel.disable_delete_notify === 0 ? "0 (ON)" : sel.disable_delete_notify === 1 ? "1 (OFF)" : "-";
    }
    document.getElementById("sideModeText").textContent = b.is_portable ? t("status_portable") : t("status_installed");
    document.getElementById("navSigBadge").textContent = `${b.catalog_count || 200}+`;
    document.getElementById("navFoundBadge").textContent = String((b.stats && b.stats.total_items) || 0);
  }

  function stormCloseSelectMenu() {
    const existing = document.getElementById("stormSelectPortal");
    if (existing) existing.remove();
    document.querySelectorAll(".storm-select-trigger.open").forEach((el) => el.classList.remove("open"));
  }

  function stormOpenSelectMenu(selectEl, triggerEl) {
    stormCloseSelectMenu();
    if (triggerEl) triggerEl.classList.add("open");
    const portal = document.createElement("div");
    portal.id = "stormSelectPortal";
    portal.className = "ss-portal";
    const menu = document.createElement("div");
    menu.className = "ss-menu";

    const row = selectEl.closest(".form-row");
    const lblEl = row ? row.querySelector(".form-label") : null;
    const lblIconSvg = lblEl ? lblEl.querySelector("svg") : null;
    const headTitle = (lblEl && lblEl.textContent.trim()) || selectEl.getAttribute("aria-label") || "";

    if (headTitle) {
      const head = document.createElement("div");
      head.className = "ss-head";
      head.innerHTML = `<span class="ss-head-title">${lblIconSvg ? lblIconSvg.outerHTML : ""}<span>${esc(headTitle)}</span></span>`;
      menu.appendChild(head);
    }

    const list = document.createElement("div");
    list.className = "ss-list";
    Array.from(selectEl.options).forEach((opt) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "ss-item" + (opt.value === selectEl.value ? " active" : "");
      btn.innerHTML = `<span class="ss-mark"></span><span class="ss-label">${esc(opt.textContent)}</span>`;
      btn.addEventListener("click", () => {
        selectEl.value = opt.value;
        selectEl.dispatchEvent(new Event("change", { bubbles: true }));
        stormSyncSelectTrigger(selectEl);
        stormCloseSelectMenu();
      });
      list.appendChild(btn);
    });
    menu.appendChild(list);

    let downOnBackdrop = false;
    portal.addEventListener("pointerdown", (e) => { downOnBackdrop = e.target === portal; });
    portal.addEventListener("click", (e) => { if (e.target === portal && downOnBackdrop) stormCloseSelectMenu(); });
    portal.appendChild(menu);
    document.body.appendChild(portal);
  }

  function stormSyncSelectTrigger(selectEl) {
    if (!selectEl) return;
    selectEl.classList.add("storm-select-native");
    let trig = selectEl.nextElementSibling;
    if (!trig || !trig.classList.contains("storm-select-trigger")) {
      trig = document.createElement("button");
      trig.type = "button";
      trig.className = "storm-select-trigger";
      trig.addEventListener("click", () => stormOpenSelectMenu(selectEl, trig));
      selectEl.insertAdjacentElement("afterend", trig);
    }
    const selOpt = selectEl.options[selectEl.selectedIndex];
    const lbl = selOpt ? selOpt.textContent : "";
    const row = selectEl.closest(".form-row");
    const lblEl = row ? row.querySelector(".form-label") : null;
    const ico = lblEl ? lblEl.querySelector("svg") : null;
    trig.innerHTML = `<span class="ss-trig-left">${ico ? ico.outerHTML : ""}<span>${esc(lbl)}</span></span><svg class="ss-chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg>`;
  }

  function updateStatusBar() {
    const b = appState.backend;
    if (!b) return;
    document.getElementById("sbBrand").textContent = `STORM RECOVERY ${b.version}`;
    document.getElementById("titleText").textContent = `STORM RECOVERY ${b.version}`;
    document.getElementById("sbStateText").textContent = b.is_scanning ? (b.is_paused ? t("status_paused") : t("status_scanning")) : t("status_ready");
    document.getElementById("syncText").textContent = b.is_scanning ? t("status_scanning").toUpperCase() : t("status_ready").toUpperCase();
    const sel = (b.drives || []).find((d) => d.id === appState.selectedDriveId);
    document.getElementById("sbSummary").textContent = sel ? `${sel.id} ${sel.file_system}${sel.is_nvme ? " NVMe" : ""} (TRIM = ${sel.disable_delete_notify ?? "-"})` : "-";
    document.getElementById("sbTelemetry").textContent = `${t("sb_ram")}: ${b.ram_mb || 0} MB | ${t("sb_threads")}: ${b.thread_count || 0} | ${b.is_portable ? t("status_portable") : t("status_installed")}`;
  }

  function drawChart() {
    const canvas = document.getElementById("scanChartCanvas");
    if (!canvas) return;
    const wrap = canvas.parentElement;
    const w = wrap.clientWidth || 600;
    const h = wrap.clientHeight || 158;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    const ctx = canvas.getContext("2d");
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, w, h);

    const isDay = document.body.classList.contains("theme-day");
    const gridCol = isDay ? "rgba(15,23,42,0.09)" : "rgba(255,255,255,0.08)";
    const textCol = isDay ? "#4b5565" : "#9aa7c2";
    const accent = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() || "#8B5CF6";
    const rgb = hexToRgb(accent);

    const pts = appState.speedHistory;
    const maxVal = Math.max(100, ...pts, 500);
    const padR = 56, padT = 14, padB = 18, padL = 12;
    const gw = w - padL - padR;
    const gh = h - padT - padB;

    ctx.strokeStyle = gridCol;
    ctx.fillStyle = textCol;
    ctx.font = `10px ${document.body.style.fontFamily || "Century Gothic"}`;
    ctx.textAlign = "right";
    for (let i = 0; i <= 4; i++) {
      const y = padT + (gh * i) / 4;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(w - padR, y);
      ctx.stroke();
      const val = Math.round(maxVal * (1 - i / 4));
      ctx.fillText(`${val} MB/s`, w - 8, y + 3);
    }

    if (pts.length < 2) {
      ctx.textAlign = "center";
      ctx.font = `12px ${document.body.style.fontFamily || "Century Gothic"}`;
      ctx.fillText(t("chart_idle"), padL + gw / 2, padT + gh / 2 + 4);
      return;
    }

    const grad = ctx.createLinearGradient(0, padT, 0, padT + gh);
    grad.addColorStop(0, `rgba(${rgb}, 0.42)`);
    grad.addColorStop(1, `rgba(${rgb}, 0.02)`);

    ctx.beginPath();
    pts.forEach((v, i) => {
      const x = padL + (gw * i) / Math.max(1, pts.length - 1);
      const y = padT + gh * (1 - Math.min(1, v / maxVal));
      if (i === 0) ctx.moveTo(x, y);
      else {
        const px = padL + (gw * (i - 1)) / Math.max(1, pts.length - 1);
        const py = padT + gh * (1 - Math.min(1, pts[i - 1] / maxVal));
        const cx = (px + x) / 2;
        ctx.bezierCurveTo(cx, py, cx, y, x, y);
      }
    });
    ctx.strokeStyle = accent;
    ctx.lineWidth = 2.4;
    ctx.stroke();

    ctx.lineTo(padL + gw, padT + gh);
    ctx.lineTo(padL, padT + gh);
    ctx.closePath();
    ctx.fillStyle = grad;
    ctx.fill();
  }

  function renderFilesTree() {
    const box = document.getElementById("filesTreeList");
    const st = (appState.backend && appState.backend.stats) || { total_items: 0, by_source: {}, by_category: {} };
    const mk = (type, val, lbl, cnt) => {
      const act = appState.treeFilter.type === type && appState.treeFilter.value === val ? "active" : "";
      return `<button class="sr-tree-item ${act}" data-tf-type="${type}" data-tf-val="${esc(val)}" type="button">
        <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(lbl)}</span>
        <span class="sr-tree-cnt tabular">${cnt}</span>
      </button>`;
    };
    let html = mk("all", "all", t("tree_all"), st.total_items || 0);
    Object.entries(st.by_source || {}).forEach(([k, v]) => {
      html += mk("source", k, t("src_" + k), v);
    });
    html += `<div style="height:6px;border-bottom:1px solid var(--border);margin:4px 0"></div>`;
    Object.entries(st.by_category || {}).forEach(([k, v]) => {
      html += mk("category", k, t("cat_" + k), v);
    });
    box.innerHTML = html;
    box.querySelectorAll("[data-tf-type]").forEach((btn) => {
      btn.onclick = () => {
        appState.treeFilter = { type: btn.dataset.tfType, value: btn.dataset.tfVal };
        renderFilesTree();
        queryFiles();
      };
    });
  }

  function queryFiles() {
    const search = document.getElementById("inpFileSearch").value || "";
    const showZeroed = document.getElementById("chkShowZeroed").checked;
    const payload = {
      search,
      category: appState.treeFilter.type === "category" ? appState.treeFilter.value : "all",
      source: appState.treeFilter.type === "source" ? appState.treeFilter.value : "all",
      sort_by: appState.sortBy,
      sort_dir: appState.sortDir,
      page: 0,
      page_size: 300,
      show_trim_zeroed: showZeroed
    };
    post("query_results", payload);
  }

  function renderResultsTable() {
    const tbody = document.getElementById("filesTableBody");
    tbody.innerHTML = appState.results.map((it) => {
      const checked = appState.selectedIds.has(it.id) ? "checked" : "";
      const sel = appState.activePreviewId === it.id ? "selected" : "";
      const hk = String(it.health || "good").toLowerCase();
      return `<tr class="${sel}" data-row-id="${esc(it.id)}">
        <td style="text-align:center"><input type="checkbox" class="row-chk" data-chk-id="${esc(it.id)}" ${checked}/></td>
        <td title="${esc(it.full_path)}">${it.is_dir ? "[DIR] " : ""}${esc(it.name)}</td>
        <td class="tabular">${it.is_dir ? "-" : fmtBytes(it.size)}</td>
        <td><span class="sr-health-pill ${hk}">${esc(t("h_" + hk))} ${it.health_pct}%</span></td>
        <td title="${esc(t("src_" + it.source))}">${esc(t("src_" + it.source))}</td>
        <td class="tabular">${fmtDate(it.modified || it.deleted_at)}</td>
      </tr>`;
    }).join("");

    tbody.querySelectorAll(".row-chk").forEach((ch) => {
      ch.onclick = (e) => {
        e.stopPropagation();
        if (ch.checked) appState.selectedIds.add(ch.dataset.chkId);
        else appState.selectedIds.delete(ch.dataset.chkId);
        updateSelectionSummary();
      };
    });
    tbody.querySelectorAll("[data-row-id]").forEach((tr) => {
      tr.onclick = () => {
        appState.activePreviewId = tr.dataset.rowId;
        renderResultsTable();
        post("preview_item", { id: appState.activePreviewId });
      };
    });
    updateSelectionSummary();
    if (!appState.activePreviewData) renderPreview();
  }

  function updateSelectionSummary() {
    const cnt = appState.selectedIds.size;
    let bytes = 0;
    appState.results.forEach((it) => {
      if (appState.selectedIds.has(it.id) && !it.is_dir) bytes += it.size || 0;
    });
    document.getElementById("selSummary").textContent = `${cnt} - ${fmtBytes(bytes)}`;
  }

  function renderPreview() {
    const box = document.getElementById("previewBody");
    const pv = appState.activePreviewData;
    const item = appState.results.find((i) => i.id === appState.activePreviewId);
    if (!pv && !item) {
      box.innerHTML = `<div style="color:var(--muted);padding:16px;text-align:center">${esc(t("pv_empty"))}</div>`;
      return;
    }
    if (appState.pvTab === "meta" && item) {
      box.innerHTML = `
        <div class="sr-meta-row"><span>${esc(t("col_name"))}</span><strong>${esc(item.name)}</strong></div>
        <div class="sr-meta-row"><span>Path</span><strong>${esc(item.full_path)}</strong></div>
        <div class="sr-meta-row"><span>${esc(t("col_size"))}</span><strong>${fmtBytes(item.size)}</strong></div>
        <div class="sr-meta-row"><span>${esc(t("col_source"))}</span><strong>${esc(t("src_" + item.source))}</strong></div>
        <div class="sr-meta-row"><span>TRIM</span><strong>${esc(item.trim_status)}</strong></div>
        <div class="sr-meta-row"><span>MFT #</span><strong>${item.mft_record ?? "-"}</strong></div>
        <div class="sr-meta-row"><span>Resident</span><strong>${item.resident ? "YES (TRIM-safe)" : "NO"}</strong></div>
        <div class="sr-meta-row"><span>Entropy</span><strong>${pv ? pv.entropy.toFixed(2) : "-"}</strong></div>
        <div class="sr-meta-row"><span>Zero %</span><strong>${pv ? pv.zero_pct.toFixed(1) + "%" : "-"}</strong></div>
        <div class="sr-meta-row"><span>Magic</span><strong>${pv ? esc(pv.magic_label) : "-"}</strong></div>
        <div style="margin-top:8px;font-size:11px;color:var(--muted)">${esc(item.notes || "")}</div>`;
      return;
    }
    if (!pv) {
      box.innerHTML = `<div style="color:var(--muted)">Loading preview...</div>`;
      return;
    }
    if (pv.error) {
      box.innerHTML = `<div style="color:var(--ico-amber);font-size:12px">${esc(pv.error)}</div>`;
      return;
    }
    if (appState.pvTab === "hex") {
      box.innerHTML = pv.hex_lines.map((l) => `<div class="sr-hex-row ${l.is_zero ? "zero" : ""}">${esc(l.offset)}  ${esc(l.hex.slice(0, 23))}  ${esc(l.ascii.slice(0, 8))}</div>`).join("") || `<div style="color:var(--muted)">Empty</div>`;
      return;
    }
    if (pv.image_data_uri) {
      box.innerHTML = `<img class="sr-pv-img" src="${pv.image_data_uri}" alt="${esc(pv.name)}"/><div style="margin-top:8px;font-size:11px;color:var(--muted);text-align:center">${esc(pv.magic_label)} - Entropy ${pv.entropy.toFixed(2)}</div>`;
    } else if (pv.text_content) {
      box.innerHTML = `<div class="sr-pv-text">${esc(pv.text_content)}</div>`;
    } else {
      box.innerHTML = `<div style="font-size:11.5px;color:var(--muted);margin-bottom:8px">${esc(pv.magic_label)} - Zero ${pv.zero_pct.toFixed(1)}%</div>` +
        pv.hex_lines.slice(0, 32).map((l) => `<div class="sr-hex-row ${l.is_zero ? "zero" : ""}">${esc(l.offset)}  ${esc(l.hex)}</div>`).join("");
    }
  }

  function renderShield() {
    const b = appState.backend;
    if (!b) return;
    const vssBox = document.getElementById("vssListBox");
    const snaps = b.vss_snapshots || [];
    vssBox.innerHTML = snaps.length
      ? snaps.map((s) => `<div class="sr-layer-row"><span><strong>${esc(s.drive_letter)}:</strong> ${esc(fmtDate(s.created_at))}</span><span class="sr-badge vss">VSS</span></div>`).join("")
      : `<div style="font-size:12px;color:var(--muted);padding:6px">${esc(t("vss_empty"))}</div>`;

    const s = b.settings || {};
    const maxSlider = document.getElementById("rngVaultMax");
    const daySlider = document.getElementById("rngVaultDays");
    maxSlider.value = s.shield_max_mb || 512;
    daySlider.value = s.shield_retention_days || 30;
    syncSliderFill(maxSlider);
    syncSliderFill(daySlider);
    document.getElementById("lblVaultMaxVal").textContent = `${maxSlider.value} MB`;
    document.getElementById("lblVaultDaysVal").textContent = `${daySlider.value} d`;
    document.getElementById("shieldVaultStats").textContent = `${(b.shield_entries || []).length} - ${fmtBytes(b.shield_vault_bytes || 0)}`;

    const fBox = document.getElementById("shieldFoldersBox");
    fBox.innerHTML = (s.shield_folders || []).map((f, i) => `<div class="sr-layer-row"><span style="overflow:hidden;text-overflow:ellipsis">${esc(f)}</span><button class="btn-3d btn-danger btn-sq-del" data-rm-sf="${i}" type="button" aria-label="Remove"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg></button></div>`).join("");
    fBox.querySelectorAll("[data-rm-sf]").forEach((btn) => {
      btn.onclick = () => {
        const next = [...(s.shield_folders || [])];
        next.splice(Number(btn.dataset.rmSf), 1);
        post("update_settings", { shield_folders: next });
      };
    });

    const eBox = document.getElementById("shieldEntriesBox");
    eBox.innerHTML = (b.shield_entries || []).slice(0, 40).map((e) => `<div class="sr-layer-row"><span style="overflow:hidden;text-overflow:ellipsis">${esc(e.name)} (${fmtBytes(e.size)})</span><button class="btn-3d btn-ghost btn-sm" data-rest-sh="${esc(e.id)}" type="button">${esc(t("btn_recover"))}</button></div>`).join("");
    eBox.querySelectorAll("[data-rest-sh]").forEach((btn) => {
      btn.onclick = () => post("shield_restore_entry", { id: btn.dataset.restSh });
    });
  }

  function renderCatalog() {
    const q = (document.getElementById("inpSigSearch").value || "").trim().toLowerCase();
    const list = (appState.catalog || []).filter((s) => !q || s.ext.toLowerCase().includes(q) || s.description.toLowerCase().includes(q) || s.category.toLowerCase().includes(q));
    document.getElementById("sigCountBadge").textContent = `${list.length}`;
    document.getElementById("sigCatalogGrid").innerHTML = list.slice(0, 260).map((s) => `<div class="sr-sig-card">
      <div class="sr-sig-top"><span>.${esc(s.ext.toUpperCase())}</span><span class="sr-badge">${esc(s.category)}</span></div>
      <div class="sr-sig-hex">${esc(s.header_hex)}</div>
      <div class="sr-sig-desc">${esc(s.description)}</div>
    </div>`).join("");

    const csBox = document.getElementById("customSigList");
    const customs = (appState.backend && appState.backend.settings && appState.backend.settings.custom_signatures) || [];
    csBox.innerHTML = customs.map((c) => `<div class="sr-layer-row"><span><strong>.${esc(c.ext)}</strong> - ${esc(c.header_hex)} (${esc(c.description)})</span><button class="btn-3d btn-danger btn-sq-del" data-rm-cs="${esc(c.id)}" type="button" aria-label="Remove"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg></button></div>`).join("");
    csBox.querySelectorAll("[data-rm-cs]").forEach((btn) => {
      btn.onclick = () => post("remove_custom_signature", { id: btn.dataset.rmCs });
    });
  }

  function syncSliderFill(el) {
    const pct = ((el.value - el.min) * 100) / (el.max - el.min || 1);
    el.style.setProperty("--range-pct", `${pct}%`);
  }

  function applyAppearancePreview() {
    const s = (appState.backend && appState.backend.settings) || { theme: "midnight", accent: "#8B5CF6", font: "Century Gothic" };
    const pv = appState.hoverPreview || {};
    const thId = (pv.theme || s.theme || "midnight").toLowerCase();
    const ac = pv.accent || s.accent || "#8B5CF6";
    const fn = pv.font || s.font || "Century Gothic";
    const th = THEMES.find((x) => x.id === thId) || THEMES[0];
    const card = document.getElementById("appearancePreview");
    if (!card) return;
    card.dataset.previewTheme = th.id;
    card.style.setProperty("--prev-bg", th.bg);
    card.style.setProperty("--prev-bg-2", th.bg2);
    card.style.setProperty("--prev-surface", th.surface);
    card.style.setProperty("--prev-text", th.text);
    card.style.setProperty("--prev-muted", th.muted);
    card.style.setProperty("--prev-accent", ac);
    card.style.setProperty("--prev-accent-fg", accentFg(ac));
    card.style.fontFamily = `"${fn}", "Century Gothic", sans-serif`;
    const sample = document.getElementById("previewFontSample");
    if (sample) sample.textContent = `Samsung 990 PRO - ${fn}`;
    const badge = document.getElementById("previewStateBadge");
    if (badge) badge.textContent = `${th.name} - ${ac} - ${FONT_LABELS[fn] || fn}`;
  }

  function renderSettingsControls() {
    const b = appState.backend;
    if (!b) return;
    const s = b.settings;

    // Language dropdown with OS auto endonym
    const osCode = detectOsLangFromState();
    const osPack = (window.STORM_LANGS || []).find((l) => l.code === osCode) || { endonym: "English" };
    const langSel = document.getElementById("setLang");
    langSel.innerHTML = `<option value="auto">${esc(t("auto_os"))} - ${esc(osPack.endonym)}</option>` +
      (window.STORM_LANGS || []).map((l) => `<option value="${l.code}">${esc(l.endonym)}</option>`).join("");
    langSel.value = s.language || "auto";

    const scaleSel = document.getElementById("setScale");
    scaleSel.innerHTML = SCALES.map((sc) => `<option value="${sc}">${sc === "auto" ? esc(t("auto_os")) : sc}</option>`).join("");
    scaleSel.value = s.scale || "auto";
    stormSyncSelectTrigger(langSel);
    stormSyncSelectTrigger(scaleSel);

    // Theme chips (ALL CAPS canonical untranslated)
    document.getElementById("themeChips").innerHTML = THEMES.map((th) => `<button class="theme-chip ${(s.theme || "midnight").toLowerCase() === th.id ? "active" : ""}" data-theme-id="${th.id}" type="button"><span class="theme-swatch" style="background:${th.swatch}"></span>${th.name}</button>`).join("");
    document.querySelectorAll("[data-theme-id]").forEach((el) => {
      el.onpointerenter = () => { appState.hoverPreview = { ...(appState.hoverPreview || {}), theme: el.dataset.themeId }; applyAppearancePreview(); };
      el.onpointerleave = () => { appState.hoverPreview = null; applyAppearancePreview(); };
      el.onclick = () => { appState.hoverPreview = null; post("update_settings", { theme: el.dataset.themeId }); };
    });

    // Accent dots
    document.getElementById("accentDots").innerHTML = ACCENTS.map((ac) => `<button class="accent-dot ${(s.accent || "#8B5CF6").toUpperCase() === ac.toUpperCase() ? "active" : ""}" data-accent-val="${ac}" style="background:${ac}" type="button" aria-label="${ac}"></button>`).join("");
    document.querySelectorAll("[data-accent-val]").forEach((el) => {
      el.onpointerenter = () => { appState.hoverPreview = { ...(appState.hoverPreview || {}), accent: el.dataset.accentVal }; applyAppearancePreview(); };
      el.onpointerleave = () => { appState.hoverPreview = null; applyAppearancePreview(); };
      el.onclick = () => { appState.hoverPreview = null; post("update_settings", { accent: el.dataset.accentVal }); };
    });

    // Font pills
    document.getElementById("fontPills").innerHTML = FONTS.map((fn) => `<button class="font-pill ${(s.font || "Century Gothic") === fn ? "active" : ""}" data-font-val="${esc(fn)}" style="font-family:'${esc(fn)}',sans-serif" type="button">${esc(FONT_LABELS[fn] || fn)}</button>`).join("");
    document.querySelectorAll("[data-font-val]").forEach((el) => {
      el.onpointerenter = () => { appState.hoverPreview = { ...(appState.hoverPreview || {}), font: el.dataset.fontVal }; applyAppearancePreview(); };
      el.onpointerleave = () => { appState.hoverPreview = null; applyAppearancePreview(); };
      el.onclick = () => { appState.hoverPreview = null; post("update_settings", { font: el.dataset.fontVal }); };
    });

    document.getElementById("setCloseToTray").checked = !!s.close_to_tray;
    document.getElementById("setAutoCheckUpdates").checked = !!s.auto_check_updates;
    document.getElementById("setFastZeroSkip").checked = !!s.fast_skip_trim_zeros;
    document.getElementById("setPreserveStruct").checked = !!s.preserve_structure;
    document.getElementById("setSameDriveGuard").checked = !!s.same_drive_guard;
    document.getElementById("setAutoPauseTrim").checked = !!s.auto_pause_trim_on_scan;
    const mc = document.getElementById("rngMaxCarve");
    mc.value = s.max_carve_mb || 2048;
    syncSliderFill(mc);
    document.getElementById("lblMaxCarveVal").textContent = `${mc.value} MB`;
    document.getElementById("sysDataDirLine").textContent = b.data_dir || "";

    document.getElementById("aboutVersion").textContent = b.version || "1.0.0";
    document.getElementById("aboutSysCard").innerHTML = `
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_ver"))}</span><strong class="tabular">${esc(b.version)}</strong></div>
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_plat"))}</span><strong>Windows x64</strong></div>
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_engine"))}</span><strong>Rust 7-Layer</strong></div>
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_mode"))}</span><strong>${b.is_portable ? t("status_portable") : t("status_installed")}</strong></div>
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_priv"))}</span><strong>${b.is_elevated ? "Admin" : "Standard"}</strong></div>
      <div class="sr-kpi"><span class="sr-kpi-lbl">${esc(t("sys_formats"))}</span><strong class="tabular">${b.catalog_count || 200}+</strong></div>`;

    applyAppearancePreview();
  }

  function openSettings(tab = "appearance") {
    appState.settingsTab = tab;
    const modal = document.getElementById("settingsModal");
    modal.classList.remove("hidden");
    const s = appState.backend && appState.backend.settings;
    const card = document.getElementById("settingsModalCard");
    if (s && s.settings_modal_w) card.style.width = `${s.settings_modal_w}px`;
    if (s && s.settings_modal_h) card.style.height = `${s.settings_modal_h}px`;
    switchSettingsTab(tab);
    renderSettingsControls();
  }

  function switchSettingsTab(tab) {
    appState.settingsTab = tab;
    document.querySelectorAll("[data-settings-tab]").forEach((b) => b.classList.toggle("active", b.dataset.settingsTab === tab));
    document.querySelectorAll(".settings-pane").forEach((p) => p.classList.toggle("active", p.id === "sp" + tab.charAt(0).toUpperCase() + tab.slice(1)));
  }

  function closeTopModal() {
    if (document.getElementById("stormSelectPortal")) {
      stormCloseSelectMenu();
      return true;
    }
    for (const id of ["recoveryResultModal", "sameDriveModal", "exitConfirmModal", "updateModal", "settingsModal"]) {
      const el = document.getElementById(id);
      if (el && !el.classList.contains("hidden")) {
        el.classList.add("hidden");
        return true;
      }
    }
    return false;
  }

  function bindEvents() {
    // Window drag & chrome
    let dragStart = null;
    document.querySelectorAll("[data-drag-region]").forEach((el) => {
      el.addEventListener("mousedown", (e) => { if (e.button === 0 && !e.target.closest("button")) dragStart = { x: e.screenX, y: e.screenY }; });
      el.addEventListener("dblclick", (e) => { if (!e.target.closest("button")) post("window_toggle_maximize"); });
    });
    window.addEventListener("mousemove", (e) => {
      if (dragStart && Math.hypot(e.screenX - dragStart.x, e.screenY - dragStart.y) >= 3) {
        dragStart = null;
        post("window_drag");
      }
    });
    window.addEventListener("mouseup", () => { dragStart = null; });

    document.getElementById("btnWinMin").onclick = () => post("window_minimize");
    document.getElementById("btnWinMax").onclick = () => post("window_toggle_maximize");
    document.getElementById("btnWinClose").onclick = () => post("window_hide_to_tray");
    document.getElementById("btnToggleSidebar").onclick = () => {
      const next = !(appState.backend && appState.backend.settings && appState.backend.settings.sidebar_collapsed);
      post("update_settings", { sidebar_collapsed: next });
    };
    document.getElementById("btnTbElevate").onclick = () => post("elevate_admin");
    document.getElementById("btnElevateAdmin").onclick = () => post("elevate_admin");
    document.getElementById("btnTbRefresh").onclick = () => post("refresh_drives");
    document.getElementById("btnRefreshDrives").onclick = () => post("refresh_drives");
    document.getElementById("btnTbGuide").onclick = () => switchTab("guide");
    document.getElementById("btnTbSettings").onclick = () => openSettings("appearance");
    document.getElementById("btnCloseSettings").onclick = () => document.getElementById("settingsModal").classList.add("hidden");

    document.querySelectorAll(".nav-pill").forEach((b) => b.onclick = () => switchTab(b.dataset.tab));
    document.querySelectorAll("[data-settings-tab]").forEach((b) => b.onclick = () => switchSettingsTab(b.dataset.settingsTab));
    document.querySelectorAll("[data-mode]").forEach((b) => b.onclick = () => {
      appState.scanMode = b.dataset.mode;
      document.querySelectorAll("[data-mode]").forEach((x) => x.classList.toggle("active", x === b));
      document.getElementById("chkLayerCarver").checked = appState.scanMode !== "quick";
    });

    const startScan = () => {
      appState.speedHistory = [];
      post("start_scan", {
        drive_id: appState.selectedDriveId,
        mode: appState.scanMode,
        target_subdir: document.getElementById("inpTargetSubdir").value,
        enable_recycle_bin: document.getElementById("chkLayerRecycle").checked,
        enable_vss: document.getElementById("chkLayerVss").checked,
        enable_mft_raw: document.getElementById("chkLayerMft").checked,
        enable_journal_i30: document.getElementById("chkLayerJournal").checked,
        enable_carver: document.getElementById("chkLayerCarver").checked,
        enable_artifacts: document.getElementById("chkLayerArtifacts").checked
      });
    };
    document.getElementById("btnStartScan").onclick = startScan;
    document.getElementById("btnSideScan").onclick = () => { switchTab("drives"); startScan(); };
    document.getElementById("btnSideOpenImg").onclick = () => post("open_disk_image");
    document.getElementById("btnPauseScan").onclick = () => post("pause_scan");
    document.getElementById("btnCancelScan").onclick = () => post("cancel_scan");
    document.getElementById("btnLoadSession").onclick = () => post("load_session");
    document.getElementById("btnSaveSession").onclick = () => post("save_session");
    document.getElementById("btnExportCsv").onclick = () => post("export_report", { format: "csv" });
    document.getElementById("btnExportJson").onclick = () => post("export_report", { format: "json" });

    document.getElementById("inpFileSearch").oninput = () => queryFiles();
    document.getElementById("chkShowZeroed").onchange = () => queryFiles();
    document.getElementById("chkSelectAllPage").onchange = (e) => {
      if (e.target.checked) appState.results.forEach((it) => appState.selectedIds.add(it.id));
      else appState.results.forEach((it) => appState.selectedIds.delete(it.id));
      renderResultsTable();
    };
    document.querySelectorAll(".sr-table th[data-sort]").forEach((th) => {
      th.onclick = () => {
        if (appState.sortBy === th.dataset.sort) appState.sortDir = appState.sortDir === "asc" ? "desc" : "asc";
        else { appState.sortBy = th.dataset.sort; appState.sortDir = "asc"; }
        queryFiles();
      };
    });
    document.querySelectorAll("[data-pvtab]").forEach((b) => b.onclick = () => {
      appState.pvTab = b.dataset.pvtab;
      document.querySelectorAll("[data-pvtab]").forEach((x) => x.classList.toggle("active", x === b));
      renderPreview();
    });
    document.getElementById("btnBrowseDest").onclick = () => post("pick_folder", { purpose: "recovery", title: "Select Destination Folder" });
    document.getElementById("btnRecoverSel").onclick = () => {
      const dest = document.getElementById("inpDestDir").value.trim();
      post("recover_items", { ids: Array.from(appState.selectedIds), dest_dir: dest, preserve_structure: true });
    };

    document.getElementById("btnPauseTrimNow").onclick = () => post("toggle_trim_guard", { pause: true });
    document.getElementById("btnRestoreTrimNow").onclick = () => post("toggle_trim_guard", { pause: false });
    document.getElementById("btnCreateVss").onclick = () => post("create_vss_snapshot", { drive: appState.selectedDriveId.endsWith(":") ? appState.selectedDriveId : "C:" });
    document.getElementById("btnAddShieldFolder").onclick = () => post("pick_folder", { purpose: "shield", title: "Select Folder to Protect" });
    document.getElementById("btnSyncShieldNow").onclick = () => post("shield_sync_now");
    document.getElementById("btnClearShield").onclick = () => post("shield_clear_vault");
    document.getElementById("rngVaultMax").oninput = (e) => { syncSliderFill(e.target); document.getElementById("lblVaultMaxVal").textContent = `${e.target.value} MB`; };
    document.getElementById("rngVaultMax").onchange = (e) => post("update_settings", { shield_max_mb: Number(e.target.value) });
    document.getElementById("rngVaultDays").oninput = (e) => { syncSliderFill(e.target); document.getElementById("lblVaultDaysVal").textContent = `${e.target.value} d`; };
    document.getElementById("rngVaultDays").onchange = (e) => post("update_settings", { shield_retention_days: Number(e.target.value) });

    document.getElementById("inpSigSearch").oninput = () => renderCatalog();
    document.getElementById("btnAddCustomSig").onclick = () => {
      const ext = document.getElementById("csExt").value.trim().replace(/^\./, "");
      const hdr = document.getElementById("csHeader").value.trim();
      if (!ext || !hdr) return toast("error", "Enter extension and Header HEX");
      post("add_custom_signature", {
        id: `cs_${Date.now()}`,
        ext,
        category: "other",
        description: document.getElementById("csDesc").value.trim() || `Custom .${ext}`,
        header_hex: hdr,
        header_offset: 0,
        footer_hex: document.getElementById("csFooter").value.trim() || null,
        max_size_bytes: 64 * 1024 * 1024,
        enabled: true
      });
    };

    document.getElementById("setLang").onchange = (e) => post("update_settings", { language: e.target.value });
    document.getElementById("setScale").onchange = (e) => post("update_settings", { scale: e.target.value });
    document.getElementById("setCloseToTray").onchange = (e) => post("update_settings", { close_to_tray: e.target.checked });
    document.getElementById("setAutoCheckUpdates").onchange = (e) => post("update_settings", { auto_check_updates: e.target.checked });
    document.getElementById("setFastZeroSkip").onchange = (e) => post("update_settings", { fast_skip_trim_zeros: e.target.checked });
    document.getElementById("setPreserveStruct").onchange = (e) => post("update_settings", { preserve_structure: e.target.checked });
    document.getElementById("setSameDriveGuard").onchange = (e) => post("update_settings", { same_drive_guard: e.target.checked });
    document.getElementById("setAutoPauseTrim").onchange = (e) => post("update_settings", { auto_pause_trim_on_scan: e.target.checked });
    document.getElementById("rngMaxCarve").oninput = (e) => { syncSliderFill(e.target); document.getElementById("lblMaxCarveVal").textContent = `${e.target.value} MB`; };
    document.getElementById("rngMaxCarve").onchange = (e) => post("update_settings", { max_carve_mb: Number(e.target.value) });

    document.getElementById("btnSetCheckUpd").onclick = () => post("check_updates", { manual: true });
    document.getElementById("btnCheckUpdatesAbout").onclick = () => post("check_updates", { manual: true });
    document.getElementById("btnOpenDataDir").onclick = () => post("open_data_dir");
    document.getElementById("btnExportBackup").onclick = () => post("export_backup");
    document.getElementById("btnImportBackup").onclick = () => post("import_backup");

    document.querySelectorAll("[data-open-url]").forEach((b) => b.onclick = () => post("open_url", { url: b.dataset.openUrl }));
    document.getElementById("btnCancelExit").onclick = () => document.getElementById("exitConfirmModal").classList.add("hidden");
    document.getElementById("btnConfirmExit").onclick = () => post("win_quit");
    document.getElementById("btnSameCancel").onclick = () => document.getElementById("sameDriveModal").classList.add("hidden");
    document.getElementById("btnSameProceed").onclick = () => {
      document.getElementById("sameDriveModal").classList.add("hidden");
      if (appState.pendingSameDrive) {
        post("recover_items", { ids: Array.from(appState.selectedIds), dest_dir: appState.pendingSameDrive, force_same_drive: true, preserve_structure: true });
      }
    };
    document.getElementById("btnCloseRecDone").onclick = () => document.getElementById("recoveryResultModal").classList.add("hidden");
    document.getElementById("btnOpenRecoveredDir").onclick = () => post("open_path", { path: appState.lastRecoveryDir });
    document.getElementById("btnLaterUpdate").onclick = () => document.getElementById("updateModal").classList.add("hidden");
    document.getElementById("btnSkipUpdate").onclick = () => {
      if (appState.updateInfo) post("skip_update_version", { version: appState.updateInfo.latest_version });
      document.getElementById("updateModal").classList.add("hidden");
    };
    document.getElementById("btnStartUpdate").onclick = () => {
      document.getElementById("updProgWrap").classList.remove("hidden");
      post("download_update", { mirror: appState.updateMirror });
    };
    document.getElementById("btnOpenReleasePage").onclick = () => {
      if (appState.updateInfo) post("open_url", { url: appState.updateMirror === "github" ? appState.updateInfo.github_release_url || appState.updateInfo.release_url : appState.updateInfo.sgw_release_url || appState.updateInfo.release_url });
    };
    document.querySelectorAll("[data-umir]").forEach((b) => b.onclick = () => {
      appState.updateMirror = b.dataset.umir;
      document.querySelectorAll("[data-umir]").forEach((x) => x.classList.toggle("active", x === b));
    });

    // Global click-outside modal close + Escape + F1 + Guide arrows
    document.querySelectorAll(".modal-backdrop").forEach((bd) => {
      bd.addEventListener("pointerdown", (e) => { if (e.target === bd) bd.classList.add("hidden"); });
    });
    window.addEventListener("keydown", (e) => {
      if (e.key === "Escape") { closeTopModal(); }
      else if (e.key === "F1") { e.preventDefault(); switchTab("guide"); }
      else if (appState.activeTab === "guide" && window.STORM_GUIDE) {
        if (e.key === "ArrowLeft") window.STORM_GUIDE.step(-1, { t, esc, openSettings, switchTab });
        if (e.key === "ArrowRight") window.STORM_GUIDE.step(1, { t, esc, openSettings, switchTab });
      }
    });

    // Resizable settings modal (Law 28)
    let mResize = null;
    document.querySelectorAll("#settingsModalCard .m-resize").forEach((h) => {
      h.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        const card = document.getElementById("settingsModalCard");
        const rect = card.getBoundingClientRect();
        mResize = { dir: h.dataset.resize, sx: e.clientX, sy: e.clientY, sw: rect.width, sh: rect.height };
        e.preventDefault();
      });
    });
    window.addEventListener("pointermove", (e) => {
      if (!mResize) return;
      const card = document.getElementById("settingsModalCard");
      const dx = e.clientX - mResize.sx;
      const dy = e.clientY - mResize.sy;
      let nw = mResize.sw, nh = mResize.sh;
      if (mResize.dir.includes("e")) nw += dx;
      if (mResize.dir.includes("w")) nw -= dx;
      if (mResize.dir.includes("s")) nh += dy;
      if (mResize.dir.includes("n")) nh -= dy;
      nw = Math.round(Math.max(540, Math.min(window.innerWidth - 32, nw)));
      nh = Math.round(Math.max(420, Math.min(window.innerHeight - 32, nh)));
      card.style.width = `${nw}px`;
      card.style.height = `${nh}px`;
    });
    window.addEventListener("pointerup", () => {
      if (!mResize) return;
      mResize = null;
      const card = document.getElementById("settingsModalCard");
      const rect = card.getBoundingClientRect();
      post("update_settings", { settings_modal_w: Math.round(rect.width), settings_modal_h: Math.round(rect.height) });
    });

    window.addEventListener("resize", () => drawChart());
  }

  // Rust -> UI global callbacks
  window.__stormReceiveState = function (st) {
    appState.backend = st;
    applyStyling();
    renderDrives();
    renderShield();
    renderSettingsControls();
    updateStatusBar();
    document.getElementById("btnPauseScan").classList.toggle("hidden", !st.is_scanning);
    document.getElementById("btnCancelScan").classList.toggle("hidden", !st.is_scanning);
    document.getElementById("btnPauseScan").textContent = st.is_paused ? t("btn_resume") : t("btn_pause");
    if (st.progress) {
      document.getElementById("scanProgFill").style.width = `${st.progress.pct}%`;
      document.getElementById("scanPctText").textContent = `${st.progress.pct}%`;
      document.getElementById("kpiSpeed").textContent = `${(st.progress.speed_mbs || 0).toFixed(1)} MB/s`;
      document.getElementById("kpiFound").textContent = String(st.progress.files_found || 0);
      document.getElementById("kpiImmune").textContent = String(st.progress.trim_immune_found || 0);
      document.getElementById("kpiSkipped").textContent = String(st.progress.zero_blocks_skipped || 0);
      document.getElementById("scanPhaseMsg").textContent = st.progress.message || "";
    }
    drawChart();
  };
  window.__stormScanProgress = function (p) {
    appState.speedHistory.push(p.speed_mbs || 0);
    if (appState.speedHistory.length > 60) appState.speedHistory.shift();
    document.getElementById("scanProgFill").style.width = `${p.pct}%`;
    document.getElementById("scanPctText").textContent = `${p.pct}%`;
    document.getElementById("kpiSpeed").textContent = `${(p.speed_mbs || 0).toFixed(1)} MB/s`;
    document.getElementById("kpiFound").textContent = String(p.files_found || 0);
    document.getElementById("kpiImmune").textContent = String(p.trim_immune_found || 0);
    document.getElementById("kpiSkipped").textContent = String(p.zero_blocks_skipped || 0);
    document.getElementById("scanPhaseMsg").textContent = p.message || "";
    drawChart();
  };
  window.__stormScanFinished = function (p) {
    window.__stormScanProgress(p);
    toast(p.cancelled ? "info" : "success", p.message || "Scan complete");
    if (!p.cancelled && p.files_found > 0) switchTab("files");
  };
  window.__stormReceiveCatalog = function (list) {
    appState.catalog = list || [];
    if (appState.activeTab === "formats") renderCatalog();
  };
  window.__stormReceiveResults = function (res) {
    appState.results = (res && res.items) || [];
    appState.totalResults = (res && res.total) || 0;
    renderResultsTable();
  };
  window.__stormReceivePreview = function (pv) {
    appState.activePreviewData = pv;
    renderPreview();
  };
  window.__stormFolderPicked = function (purpose, path) {
    if (purpose === "recovery") document.getElementById("inpDestDir").value = path;
    else if (purpose === "shield") {
      const cur = (appState.backend && appState.backend.settings && appState.backend.settings.shield_folders) || [];
      if (!cur.includes(path)) post("update_settings", { shield_folders: [...cur, path], shield_enabled: true });
    }
  };
  window.__stormWarnSameDrive = function (src, dst) {
    appState.pendingSameDrive = dst;
    document.getElementById("sameDriveMsg").textContent = `Source (${src}) and destination (${dst}) are on the same drive. Writing restored files to the same drive may overwrite unrecovered deleted clusters.`;
    document.getElementById("sameDriveModal").classList.remove("hidden");
  };
  window.__stormReceiveRecoveryResult = function (r) {
    appState.lastRecoveryDir = r.dest_dir;
    document.getElementById("recDoneSummary").textContent = `Restored ${r.recovered_count} item(s) (${fmtBytes(r.total_bytes)}), ${r.failed_count} failed -> ${r.dest_dir}`;
    document.getElementById("recoveryResultModal").classList.remove("hidden");
  };
  window.__stormOnSessionLoaded = function () { switchTab("files"); };
  window.__stormToast = toast;
  window.__stormRequestExit = () => document.getElementById("exitConfirmModal").classList.remove("hidden");
  window.__stormOpenAbout = () => openSettings("about");
  window.__stormOnUpdateChecked = function (info, manual) {
    if (!info || !info.has_update) {
      return; // Silent when up to date (Law 56)
    }
    const skipped = appState.backend && appState.backend.settings && appState.backend.settings.skipped_update_version;
    if (!manual && skipped === info.latest_version) return;
    appState.updateInfo = info;
    document.getElementById("updCurVer").textContent = info.current_version;
    document.getElementById("updNewVer").textContent = info.latest_version;
    document.getElementById("updNotesBox").textContent = info.notes || "";
    const pill = document.getElementById("btnUpdatePill");
    pill.textContent = info.latest_version;
    pill.classList.remove("hidden");
    pill.onclick = () => document.getElementById("updateModal").classList.remove("hidden");
    if (manual) document.getElementById("updateModal").classList.remove("hidden");
  };
  window.__stormOnUpdateProgress = function (_d, _t, pct) {
    document.getElementById("updProgFill").style.width = `${pct}%`;
  };
  window.__stormUpdateDownloadError = (e) => toast("error", e);
  window.__stormWindowState = () => {};

  // Boot
  bindEvents();
  if (typeof window.__STORM_BOOT_DATA__ !== "undefined") {
    window.__stormReceiveState(window.__STORM_BOOT_DATA__);
    if (window.__STORM_BOOT_CATALOG__) window.__stormReceiveCatalog(window.__STORM_BOOT_CATALOG__);
  } else {
    post("ui_ready");
  }
})();
