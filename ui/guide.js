/* STORM RECOVERY - Interactive 16-Language Visual Guide (DOM-calibrated corner pins) */
(function () {
  "use strict";

  const CHAPTERS = [
  {
    "id": "drives",
    "titleKey": "guide_ch_drives",
    "img": "/guide/drives.png",
    "jumpTab": "drives",
    "jumpKey": "guide_jump_drives",
    "pins": [
      {
        "n": 1,
        "bx": 20.9,
        "by": 15.0,
        "bw": 77.2,
        "bh": 6.0,
        "x": 20.3,
        "y": 14.4,
        "tKey": "g_d1_t",
        "dKey": "g_d1_d"
      },
      {
        "n": 2,
        "bx": 20.9,
        "by": 24.0,
        "bw": 77.2,
        "bh": 15.2,
        "x": 20.3,
        "y": 23.4,
        "tKey": "g_d2_t",
        "dKey": "g_d2_d"
      },
      {
        "n": 3,
        "bx": 20.9,
        "by": 42.4,
        "bw": 77.2,
        "bh": 21.4,
        "x": 20.3,
        "y": 41.8,
        "tKey": "g_d3_t",
        "dKey": "g_d3_d"
      },
      {
        "n": 4,
        "bx": 20.9,
        "by": 66.9,
        "bw": 77.2,
        "bh": 27.4,
        "x": 20.3,
        "y": 66.3,
        "tKey": "g_d4_t",
        "dKey": "g_d4_d"
      }
    ]
  },
  {
    "id": "files",
    "titleKey": "guide_ch_files",
    "img": "/guide/files.png",
    "jumpTab": "files",
    "jumpKey": "guide_jump_files",
    "pins": [
      {
        "n": 1,
        "bx": 20.9,
        "by": 15.1,
        "bw": 13.9,
        "bh": 71.7,
        "x": 20.3,
        "y": 14.5,
        "tKey": "g_f1_t",
        "dKey": "g_f1_d"
      },
      {
        "n": 2,
        "bx": 35.6,
        "by": 15.1,
        "bw": 40.7,
        "bh": 71.7,
        "x": 35.0,
        "y": 14.5,
        "tKey": "g_f2_t",
        "dKey": "g_f2_d"
      },
      {
        "n": 3,
        "bx": 77.0,
        "by": 15.1,
        "bw": 21.2,
        "bh": 71.7,
        "x": 76.4,
        "y": 14.5,
        "tKey": "g_f3_t",
        "dKey": "g_f3_d"
      },
      {
        "n": 4,
        "bx": 20.9,
        "by": 89.9,
        "bw": 77.2,
        "bh": 7.1,
        "x": 20.3,
        "y": 89.3,
        "tKey": "g_f4_t",
        "dKey": "g_f4_d"
      }
    ]
  },
  {
    "id": "shield",
    "titleKey": "guide_ch_shield",
    "img": "/guide/shield.png",
    "jumpTab": "shield",
    "jumpKey": "guide_jump_shield",
    "pins": [
      {
        "n": 1,
        "bx": 20.9,
        "by": 13.9,
        "bw": 38.1,
        "bh": 45.4,
        "x": 20.3,
        "y": 13.3,
        "tKey": "g_s1_t",
        "dKey": "g_s1_d"
      },
      {
        "n": 2,
        "bx": 60.1,
        "by": 13.9,
        "bw": 38.1,
        "bh": 45.4,
        "x": 59.5,
        "y": 13.3,
        "tKey": "g_s2_t",
        "dKey": "g_s2_d"
      },
      {
        "n": 3,
        "bx": 20.9,
        "by": 62.9,
        "bw": 77.2,
        "bh": 37.1,
        "x": 20.3,
        "y": 62.3,
        "tKey": "g_s3_t",
        "dKey": "g_s3_d"
      }
    ]
  },
  {
    "id": "settings",
    "titleKey": "guide_ch_settings",
    "img": "/guide/settings.png",
    "jumpAction": "settings",
    "jumpKey": "guide_jump_settings",
    "pins": [
      {
        "n": 1,
        "bx": 16.7,
        "by": 11.9,
        "bw": 66.5,
        "bh": 5.4,
        "x": 16.1,
        "y": 11.3,
        "tKey": "g_o1_t",
        "dKey": "g_o1_d"
      },
      {
        "n": 2,
        "bx": 18.0,
        "by": 19.4,
        "bw": 63.9,
        "bh": 9.5,
        "x": 17.4,
        "y": 18.8,
        "tKey": "g_o2_t",
        "dKey": "g_o2_d"
      },
      {
        "n": 3,
        "bx": 18.0,
        "by": 30.0,
        "bw": 63.9,
        "bh": 23.1,
        "x": 17.4,
        "y": 29.4,
        "tKey": "g_o3_t",
        "dKey": "g_o3_d"
      },
      {
        "n": 4,
        "bx": 18.0,
        "by": 54.2,
        "bw": 63.9,
        "bh": 10.0,
        "x": 17.4,
        "y": 53.6,
        "tKey": "g_o4_t",
        "dKey": "g_o4_d"
      }
    ]
  }
];

  const Guide = {
    chapterIdx: 0,
    pinIdx: 0,
    setChapters(list) {
      if (Array.isArray(list) && list.length) {
        CHAPTERS.splice(0, CHAPTERS.length, ...list);
      }
    },
    render(root, app) {
      if (!root) return;
      const ch = CHAPTERS[this.chapterIdx] || CHAPTERS[0];
      const activePin = ch.pins[this.pinIdx] || ch.pins[0];
      const isRtl = document.documentElement.dir === "rtl";
      root.innerHTML = `<div class="guide-shell">
        <div class="page-head">
          <div>
            <h1 class="page-title">${app.esc(app.t("guide_title"))}</h1>
            <p class="page-sub">${app.esc(app.t("guide_sub"))}</p>
          </div>
          <button class="btn-3d btn-primary" id="btnGuideJump" type="button">${app.esc(app.t(ch.jumpKey))}</button>
        </div>
        <div class="guide-tabs">
          ${CHAPTERS.map((c, i) => `<button class="guide-tab ${i === this.chapterIdx ? "active" : ""}" data-gch="${i}" type="button">${app.esc(app.t(c.titleKey))}</button>`).join("")}
        </div>
        <div class="guide-grid">
          <div class="guide-left-col">
            <div class="guide-shot-wrap">
              <img src="${ch.img}" alt="${app.esc(app.t(ch.titleKey))}" draggable="false"/>
              ${ch.pins.map((p, i) => {
                const bx = isRtl ? 100 - p.bx - p.bw : p.bx;
                const px = isRtl ? 100 - p.x : p.x;
                return `<div class="guide-box ${i === this.pinIdx ? "active" : ""}" style="left:${bx}%;top:${p.by}%;width:${p.bw}%;height:${p.bh}%"></div>
                  <button class="guide-pin ${i === this.pinIdx ? "active" : ""}" data-gpin="${i}" type="button" style="left:${px}%;top:${p.y}%" aria-label="${app.esc(app.t(p.tKey))}">${p.n}</button>`;
              }).join("")}
            </div>
            <div class="guide-kb-strip">
              <strong class="guide-kb-title">${app.esc(app.t("kb_title"))}:</strong>
              <span><kbd>F1</kbd> ${app.esc(app.t("kb_guide_f1"))}</span>
              <span><kbd>&larr;/&rarr;</kbd> ${app.esc(app.t("kb_guide_arrows"))}</span>
              <span><kbd>Esc</kbd> ${app.esc(app.t("kb_esc"))}</span>
            </div>
          </div>
          <div class="guide-steps">
            <div class="guide-steps-list">
              ${ch.pins.map((p, i) => `<div class="guide-step-card ${i === this.pinIdx ? "active" : ""}" data-gpin="${i}">
                <div class="guide-card-num">${p.n}</div>
                <div style="min-width:0">
                  <h4>${app.esc(app.t(p.tKey))}</h4>
                  <p>${app.esc(app.t(p.dKey))}</p>
                </div>
              </div>`).join("")}
            </div>
            <div class="guide-nav-row">
              <button class="btn-3d btn-sm btn-ghost" id="btnGuidePrev" type="button">${app.esc(app.t("guide_prev"))}</button>
              <span class="guide-counter tabular">${activePin.n} / ${ch.pins.length}</span>
              <button class="btn-3d btn-sm btn-primary" id="btnGuideNext" type="button">${app.esc(app.t("guide_next"))}</button>
            </div>
          </div>
        </div>
      </div>`;
      root.querySelectorAll("[data-gch]").forEach((b) => {
        b.onclick = () => { this.chapterIdx = Number(b.dataset.gch); this.pinIdx = 0; this.render(root, app); };
      });
      root.querySelectorAll("[data-gpin]").forEach((el) => {
        el.onclick = () => { this.pinIdx = Number(el.dataset.gpin); this.render(root, app); };
      });
      const prev = document.getElementById("btnGuidePrev");
      if (prev) prev.onclick = () => { this.pinIdx = (this.pinIdx - 1 + ch.pins.length) % ch.pins.length; this.render(root, app); };
      const next = document.getElementById("btnGuideNext");
      if (next) next.onclick = () => { this.pinIdx = (this.pinIdx + 1) % ch.pins.length; this.render(root, app); };
      const jump = document.getElementById("btnGuideJump");
      if (jump) jump.onclick = () => {
        if (ch.jumpAction === "settings") app.openSettings();
        else app.switchTab(ch.jumpTab || "drives");
      };
    },
    step(delta, app) {
      const ch = CHAPTERS[this.chapterIdx] || CHAPTERS[0];
      this.pinIdx = (this.pinIdx + delta + ch.pins.length) % ch.pins.length;
      const root = document.getElementById("guideViewRoot");
      if (root) this.render(root, app);
    }
  };
  window.STORM_GUIDE = Guide;
})();
