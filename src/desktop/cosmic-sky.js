// Adapted from Black Cosmic Sky by nlovx, MIT. See assets/third-party/cosmic/LICENSE.
// Only the starfield renderer is retained. Juniper owns its mounting and settings.
(() => {
  // Living sky: stars drift in three depth layers and twinkle; now and then one flares
  // and a small, faint comet leaves it. One canvas, ~30fps, paused while the window is hidden.
  const TAU = Math.PI * 2;
  const rand = (a, b) => a + Math.random() * (b - a);
  const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");

  const makeGlow = rgb => {
    const c = document.createElement("canvas");
    c.width = c.height = 64;
    const g = c.getContext("2d");
    const grad = g.createRadialGradient(32, 32, 0, 32, 32, 32);
    grad.addColorStop(0, `rgba(${rgb},1)`);
    grad.addColorStop(0.16, `rgba(${rgb},.5)`);
    grad.addColorStop(1, `rgba(${rgb},0)`);
    g.fillStyle = grad;
    g.fillRect(0, 0, 64, 64);
    return c;
  };
  const glows = [makeGlow("255,255,255"), makeGlow("190,214,255"), makeGlow("255,230,200")];
  const fills = ["#fff", "#c4d8ff", "#ffe8cc"];

  function startSky(host, root, win = window) {
    const doc = win.document;
    const motionEnabled = () => root.dataset.motion === "true" && !reduceMotion.matches;
    const canvas = doc.createElement("canvas");
    canvas.id = "juniper-cosmic-sky";
    canvas.setAttribute("aria-hidden", "true");
    host.prepend(canvas);
    const ctx = canvas.getContext("2d");
    if (!ctx) { canvas.remove(); return null; }
    let W = 0, H = 0, stars = [], comet = null, pending = null, nextComet = 3, last = 0, elapsed = 0, raf = 0, speed = 1;
    let screenX = win.screenX, screenY = win.screenY, movingUntil = 0;

    const resize = () => {
      W = win.innerWidth; H = win.innerHeight;
      // The soft starfield can use a smaller backing surface than the UI on high-DPI displays.
      const dpr = Math.min(win.devicePixelRatio || 1, 1.5, Math.sqrt(2_000_000 / Math.max(1, W * H)));
      canvas.width = Math.round(W * dpr); canvas.height = Math.round(H * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      const n = Math.round(Math.min(220, Math.max(18, (W * H) / 11000)));
      stars = Array.from({ length: n }, () => {
        const depth = Math.random() ** 1.6; // many far stars, few near ones
        return {
          x: rand(0, W), y: rand(0, H), depth,
          r: 0.7 + depth * 1.1, base: 0.5 + depth * 0.45,
          tw: rand(0.4, 1.4), ph: rand(0, TAU),
          vx: -(3 + depth * 13), vy: 1.2 + depth * 5, // px/s, slow drift down-left
          tint: Math.random() < 0.12 ? 1 : Math.random() < 0.08 ? 2 : 0, flare: 0,
        };
      });
      draw(elapsed);
    };

    function spawnComet() {
      const pool = stars.filter(s => s.depth > 0.25 && s.x > W * 0.46 && s.x < W * 0.94 && s.y < H * 0.42);
      const s = pool[Math.floor(Math.random() * pool.length)];
      if (s) s.flare = 1;
      const a = rand(24, 40) * Math.PI / 180;
      pending = {
        at: 0.23, x: s?.x ?? W * 0.76, y: s?.y ?? H * 0.22, dx: -Math.cos(a), dy: Math.sin(a),
        speed: Math.min(W * 0.72, rand(245, 305)), len: rand(85, 128), life: rand(1.15, 1.48),
      };
    }

    function update(dt, t) {
      const fast = root.dataset.starsMotion === "true";
      speed += ((fast ? 1.75 : 0.65) - speed) * Math.min(1, dt * 2.5);
      for (const s of stars) {
        s.x += s.vx * dt * speed; s.y += s.vy * dt * speed;
        if (s.x < -4) { s.x = W + 4; s.y = rand(0, H); }
        if (s.y > H + 4) { s.y = -4; s.x = rand(0, W); }
        if (s.flare > 0) s.flare = Math.max(0, s.flare - dt * 1.1);
      }
      if (!comet && !pending && t > nextComet) { spawnComet(); nextComet = t + (fast ? rand(7, 12) : rand(10, 17)); }
      if (pending) {
        pending.at -= dt;
        if (pending.at <= 0) { comet = { ...pending, age: 0 }; pending = null; }
      }
      if (comet) {
        comet.age += dt;
        comet.x += comet.dx * comet.speed * dt; comet.y += comet.dy * comet.speed * dt;
        comet.speed *= 1 - 0.25 * dt;
        if (comet.age >= comet.life) comet = null;
      }
    }

    function draw(t) {
      ctx.clearRect(0, 0, W, H);
      for (const s of stars) {
        const tw = 0.78 + 0.22 * Math.sin(t * s.tw + s.ph);
        const a = Math.min(1, s.base * tw + s.flare * 0.6);
        ctx.fillStyle = fills[s.tint];
        ctx.globalAlpha = a;
        ctx.beginPath(); ctx.arc(s.x, s.y, s.r * (1 + s.flare * 0.6), 0, TAU); ctx.fill();
        if (s.depth > 0.78 || s.flare > 0) {
          const size = s.r * 11 * (1 + s.flare * 1.2);
          ctx.globalAlpha = a * 0.45;
          ctx.drawImage(glows[s.tint], s.x - size / 2, s.y - size / 2, size, size);
          if (tw > 0.97 || s.flare > 0.3) { // little four-point sparkle at the peak
            ctx.globalAlpha = a * 0.5; ctx.strokeStyle = fills[s.tint]; ctx.lineWidth = 0.6;
            const k = s.r * 4.5 * (1 + s.flare);
            ctx.beginPath(); ctx.moveTo(s.x - k, s.y); ctx.lineTo(s.x + k, s.y); ctx.moveTo(s.x, s.y - k); ctx.lineTo(s.x, s.y + k); ctx.stroke();
          }
        }
      }
      if (comet) {
        const p = comet.age / comet.life;
        const alpha = 0.9 * (p < 0.12 ? p / 0.12 : Math.pow(1 - p, 1.25));
        const len = comet.len * Math.min(1, comet.age / 0.25);
        const tx = comet.x - comet.dx * len, ty = comet.y - comet.dy * len;
        const grad = ctx.createLinearGradient(comet.x, comet.y, tx, ty);
        grad.addColorStop(0, `rgba(255,255,255,${alpha})`);
        grad.addColorStop(0.3, `rgba(196,216,255,${alpha * 0.35})`);
        grad.addColorStop(1, "rgba(196,216,255,0)");
        ctx.globalAlpha = 1; ctx.strokeStyle = grad; ctx.lineWidth = 1.55; ctx.lineCap = "round";
        ctx.beginPath(); ctx.moveTo(comet.x, comet.y); ctx.lineTo(tx, ty); ctx.stroke();
        ctx.globalAlpha = alpha; ctx.drawImage(glows[1], comet.x - 8, comet.y - 8, 16, 16);
      }
      ctx.globalAlpha = 1;
    }

    const frame = now => {
      raf = win.requestAnimationFrame(frame);
      if (now - last < 33) return; // ~30fps is plenty for a slow sky
      const dt = Math.min(0.1, (now - last) / 1000);
      last = now;
      const x = win.screenX, y = win.screenY;
      if (x !== screenX || y !== screenY) {
        screenX = x;
        screenY = y;
        movingUntil = now + 150;
      }
      if (now < movingUntil || resizeTimer || root.dataset.resizing === "true") return;
      elapsed += dt;
      update(dt, elapsed);
      draw(elapsed);
    };
    const run = () => {
      win.cancelAnimationFrame(raf);
      if (motionEnabled() && !doc.hidden) {
        last = win.performance.now();
        raf = win.requestAnimationFrame(frame);
      } else if (!motionEnabled()) {
        comet = pending = null;
        draw(elapsed);
      }
    };

    let resizeTimer = 0;
    const scheduleResize = () => {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => { resizeTimer = 0; resize(); }, 150);
    };
    win.addEventListener("resize", scheduleResize);
    doc.addEventListener("visibilitychange", run);
    resize();
    return {
      run,
      stop: () => { win.cancelAnimationFrame(raf); doc.removeEventListener("visibilitychange", run); win.removeEventListener("resize", scheduleResize); clearTimeout(resizeTimer); canvas.remove(); },
    };
  }

  let sky = null;
  let observer = null;
  const sync = () => {
    const root = document.getElementById("juniper");
    if (root?.dataset.stars === "true") {
      sky ??= startSky(document.body, root);
      sky?.run();
    } else {
      sky?.stop();
      sky = null;
    }
  };
  function attach() {
    const root = document.getElementById("juniper");
    if (!root) return false;
    observer?.disconnect();
    new MutationObserver(sync).observe(root, {attributes: true, attributeFilter: ["data-stars", "data-stars-motion", "data-motion"]});
    reduceMotion.addEventListener("change", sync);
    sync();
    return true;
  }
  if (!attach()) {
    observer = new MutationObserver(attach);
    observer.observe(document.documentElement, {subtree: true, childList: true});
  }
})();
