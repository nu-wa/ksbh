// The dotted city behind the home page, the error pages and the browser check.
//
//   <canvas class="ksbh-city">              windows glow, and the sky follows the mouse
//   <canvas class="ksbh-city" data-down>    the windows go out (5xx pages)
//   #loading-progress on the page           windows light up with its width
//   a "ksbh:done" event on the document     the sun rises
//
// Copied to docs/static/js by `cargo xtask css`. Edit crates/ksbh-ui/static/js/city.js.
(() => {
  const canvas = document.querySelector("canvas.ksbh-city");
  const ctx = canvas?.getContext("2d");
  if (!ctx) return;

  const lightsOut = "down" in canvas.dataset;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const progressBar = document.getElementById("loading-progress");
  const AMBER = "#ffb732";
  // The city is drawn in the page text colour, so it follows the theme.
  const INK = getComputedStyle(canvas).color;
  // Sky dots go from dim to bright blue.
  const BLUES = Array.from({ length: 8 }, (_, i) => {
    const mix = (from, to) => Math.round(from + ((to - from) * i) / 7);
    return `rgb(${mix(52, 223)},${mix(64, 231)},${mix(104, 255)})`;
  });

  let width, height, cell, cols, rows;
  let tone; // brightness of the city per cell, 0 is sky
  let horizon; // first city row per column
  let glow; // light left by the mouse, per cell
  let veil; // how visible the sky is per cell, low behind text
  let windows, stars, lamp, sunX, sunY;
  let layer, layerCtx, rowsBuilt; // finished rows of the city, drawn once

  const ease = (v) => {
    const x = Math.max(0, Math.min(1, v));
    return x * x * (3 - 2 * x);
  };
  // The same cell always gets the same random number.
  const hash = (x, y) => {
    const s = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
    return s - Math.floor(s);
  };
  const dots = (target, color, list) => {
    target.beginPath();
    for (let i = 0; i < list.length; i += 3) {
      target.moveTo(list[i] + list[i + 2], list[i + 1]);
      target.arc(list[i], list[i + 1], list[i + 2], 0, 7);
    }
    target.fillStyle = color;
    target.fill();
  };

  const buildCity = () => {
    let seed = 7;
    const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
    const int = (min, max) => min + Math.floor(random() * (max - min + 1));
    const block = (x, y, w, h, value) => {
      for (let j = Math.max(0, y); j < Math.min(rows, y + h); j++)
        for (let i = Math.max(0, x); i < Math.min(cols, x + w); i++) tone[j * cols + i] = value;
    };

    const mosque = Math.round(cols * (width > 820 ? 0.74 : 0.72));
    const scale = Math.min(1, rows / 108);
    const hill = (x) =>
      scale *
      (17 +
        27 * Math.exp(-(((x - mosque) / Math.max(24, cols * 0.17)) ** 2)) +
        5 * Math.exp(-(((x - cols * 0.16) / (cols * 0.12)) ** 2)));
    const ground = rows - Math.round(hill(mosque)) + 3;
    sunX = mosque;
    sunY = ground;

    // Minaret.
    block(mosque - 13, ground - 23, 6, 30, 0.5);
    block(mosque - 8, ground - 23, 1, 30, 0.16);
    block(mosque - 14, ground - 24, 8, 1, 0.95);
    block(mosque - 12, ground - 30, 4, 6, 0.7);
    block(mosque - 11, ground - 28, 2, 3, 0);
    windows.push([mosque - 11, ground - 28, 2]);
    block(mosque - 11, ground - 31, 2, 1, 0.9);
    block(mosque - 10, ground - 34, 1, 3, 0.6);
    // Prayer hall and dome, lit from the left.
    block(mosque - 3, ground - 6, 20, 12, 0.45);
    block(mosque - 4, ground - 7, 22, 1, 0.95);
    for (let y = 0; y < 9; y++) {
      const half = Math.round(Math.sqrt(81 - (8.5 - y) ** 2) * 0.95);
      for (let i = -half; i <= half; i++)
        block(mosque + 7 + i, ground - 16 + y, 1, 1, i > half * 0.35 ? 0.3 : 0.85);
    }
    block(mosque + 7, ground - 20, 1, 4, 0.7);

    // Houses, five rows of them, the nearest last and brightest.
    [0.13, 0.22, 0.34, 0.5, 0.72].forEach((value, depth) => {
      for (let x = -int(0, 6), w; x < cols; x += w) {
        w = int(9, 15);
        const roof = Math.round(hill(x + w / 2) * (1 - depth * 0.2) + int(-2, 2));
        const top = rows - Math.max(5, roof);
        windows = windows.filter(([wx, wy]) => wx < x - 1 || wx >= x + w || wy < top - 1);
        block(x, top, w, rows - top, value);
        block(x + w - 1, top, 1, rows - top, value * 0.22);
        block(x, top, w - 1, 1, Math.min(1, value * 1.5));
        if (random() < 0.25) block(x + 2, top - 2, 3, 2, value);
        const across = w > 11 ? 3 : 2;
        const gap = (w - 1) / across;
        for (let floor = 0; floor < (depth > 2 ? 2 : 1); floor++)
          for (let i = 0; i < across; i++) {
            if (random() >= 0.72) continue;
            const wx = x + Math.floor(gap * i + gap / 2);
            const wy = top + 3 + floor * 6;
            block(wx, wy, 1, 2, 0);
            if (random() < 0.62) windows.push([wx, wy, 1]);
          }
      }
    });
    windows = windows.filter(([, y]) => y < rows - 2);
    const middle = windows.filter(([x, , w]) => x > cols * 0.3 && x < cols * 0.62 && w === 1);
    lamp = middle[middle.length >> 1] ?? windows[0];
  };

  const buildSky = () => {
    const origin = canvas.getBoundingClientRect();
    const texts = [...document.querySelectorAll(".ksbh-city-text > *")].map((element) => {
      const box = element.getBoundingClientRect();
      return [box.left, box.top, box.right, box.bottom].map((v, i) => v - (i % 2 ? origin.top : origin.left));
    });
    for (let x = 0; x < cols; x++) {
      horizon[x] = rows;
      for (let y = rows - 1; y >= 0; y--) if (tone[y * cols + x]) horizon[x] = y;
      for (let y = 0; y < rows; y++) {
        const px = (x + 0.5) * cell;
        const py = (y + 0.5) * cell;
        const away = Math.min(
          60,
          ...texts.map(([l, t, r, b]) => Math.hypot(Math.max(l - px, px - r, 0), Math.max(t - py, py - b, 0))),
        );
        veil[y * cols + x] = 0.12 + 0.88 * ease(away / 60);
        if (y < horizon[x] && y < rows - 12 && away > 14 && hash(x, y) < 0.007) stars.push([px, py, hash(y, x), y * cols + x]);
      }
    }
  };

  const resize = () => {
    const box = canvas.getBoundingClientRect();
    if (!box.width || !box.height) return;
    width = box.width;
    height = box.height;
    const ratio = Math.min(devicePixelRatio || 1, 2);
    canvas.width = width * ratio;
    canvas.height = height * ratio;
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    layer = document.createElement("canvas");
    layer.width = canvas.width;
    layer.height = canvas.height;
    layerCtx = layer.getContext("2d");
    layerCtx.setTransform(ratio, 0, 0, ratio, 0, 0);
    rowsBuilt = 0;

    cell = Math.min(8, Math.max(4.4, width / 190));
    cols = Math.ceil(width / cell);
    rows = Math.ceil(height / cell);
    tone = new Float32Array(cols * rows);
    glow = new Float32Array(cols * rows);
    veil = new Float32Array(cols * rows);
    horizon = new Int16Array(cols);
    windows = [];
    stars = [];
    buildCity();
    buildSky();
    if (still) draw(60, 0);
  };

  const pointer = { x: 0, y: 0, followX: 0, followY: 0, inside: false };
  let rings = [];
  let progress = 0;
  let doneAt = Infinity;

  // The city grows from the ground up. A finished row moves to `layer`.
  const drawCity = (time) => {
    const row = (y, size) => {
      const list = [];
      for (let x = 0; x < cols; x++) {
        const value = tone[y * cols + x];
        if (value) list.push((x + 0.5) * cell, (y + 0.5) * cell, cell * 0.45 * Math.sqrt(value) * size);
      }
      return list;
    };
    const grown = (fromBottom) => ease((time - fromBottom * 0.012) / 0.5);
    while (rowsBuilt < rows && grown(rowsBuilt) === 1) dots(layerCtx, INK, row(rows - 1 - rowsBuilt++, 1));
    ctx.drawImage(layer, 0, 0, width, height);
    const growing = [];
    for (let i = rowsBuilt; i < rows && grown(i) > 0; i++) growing.push(...row(rows - 1 - i, grown(i)));
    dots(ctx, INK, growing);
  };

  const drawSky = (time, step) => {
    const fromX = pointer.followX;
    const fromY = pointer.followY;
    const follow = 1 - Math.exp(-step * 12);
    pointer.followX += (pointer.x - fromX) * follow;
    pointer.followY += (pointer.y - fromY) * follow;
    const moveX = pointer.followX - fromX;
    const moveY = pointer.followY - fromY;
    const moved = moveX * moveX + moveY * moveY;
    const reach = cell * 14;
    const rise = 1 - Math.exp(-step * 16);
    const fall = Math.exp(-step * 1.9);
    rings = rings.filter((ring) => time - ring.start < 1.6);
    const dawn = ease((time - doneAt) / 1.3);
    const sunReach = Math.max(cols, rows) * 0.62 * dawn;

    const blues = BLUES.map(() => []);
    const amber = [];
    for (let y = 0; y < rows; y++)
      for (let x = 0; x < cols; x++) {
        const i = y * cols + x;
        const px = (x + 0.5) * cell;
        const py = (y + 0.5) * cell;
        let light = 0;
        if (pointer.inside) {
          // Distance to the path the light took since the last frame, so a fast mouse leaves no gaps.
          const along = moved ? Math.max(0, Math.min(1, ((px - fromX) * moveX + (py - fromY) * moveY) / moved)) : 0;
          const near = 1 - Math.hypot(px - fromX - moveX * along, py - fromY - moveY * along) / reach;
          if (near > 0) light = ease(near) * 0.9;
        }
        glow[i] = light > glow[i] ? glow[i] + (light - glow[i]) * rise : glow[i] * fall;
        if (y >= horizon[x]) continue;

        let wave = 0;
        for (const ring of rings) {
          const age = (time - ring.start) / 1.6;
          const off = (Math.hypot(px - ring.x, py - ring.y) - ease(age ** 0.7) * cell * 60) / (cell * 3.5);
          wave = Math.max(wave, Math.exp(-off * off) * (1 - age) * 0.8);
        }

        const sun = dawn && Math.max(0, 1 - Math.hypot(x - sunX, (y - sunY) * 1.15) / sunReach) * veil[i];
        const sky = Math.max(glow[i], wave) * veil[i];
        if (sun > sky && sun > 0.02) amber.push(px, py, cell * 0.46 * Math.sqrt(sun));
        else if (sky > 0.02) blues[Math.min(7, Math.floor(sky * 9))].push(px, py, cell * 0.44 * Math.sqrt(sky));
      }
    blues.forEach((list, i) => dots(ctx, BLUES[i], list));
    dots(ctx, AMBER, amber);

    const twinkle = [];
    for (const [x, y, phase, i] of stars) {
      const size = 0.17 + 0.08 * Math.sin(time * 0.8 + phase * 40) + 0.3 * glow[i];
      twinkle.push(x, y, cell * size * ease(time - phase) * (1 - dawn));
    }
    dots(ctx, INK, twinkle);
  };

  const drawWindows = (time, step) => {
    const target = still ? 1 : parseFloat(progressBar?.style.width) / 100 || 0;
    progress += (target - progress) * (still ? 1 : 1 - Math.exp(-step * 3));
    const list = [];
    for (const [x, y, size] of windows) {
      const phase = hash(x, y);
      let light = ease((time - 1.1 - phase) / 0.6);
      if (lightsOut) {
        if (x !== lamp[0] || y !== lamp[1]) light *= 1 - ease((time - 2.8 - (x / cols) * 1.8) / 0.6);
      } else if (progressBar) {
        light *= Math.max(ease((progress * 1.1 - x / cols) * 9), ease((time - doneAt) / 0.5));
      } else if (size === 1) {
        light *= ease(1.7 + 2.4 * Math.sin(time * 0.16 + phase * 60));
      }
      light = Math.max(light, Math.min(1, glow[y * cols + x] * 1.6));
      if (light < 0.02) continue;
      for (let j = 0; j <= size; j++)
        for (let i = 0; i < size; i++) list.push((x + i + 0.5) * cell, (y + j + 0.5) * cell, cell * 0.47 * light);
    }
    dots(ctx, AMBER, list);
  };

  const draw = (time, step) => {
    ctx.clearRect(0, 0, width, height);
    drawSky(time, step);
    drawCity(time);
    drawWindows(time, step);
  };

  let start;
  let last;
  const frame = (now) => {
    start ??= now;
    // A tab that was in the background continues where it stopped.
    const step = Math.min(0.05, (now - (last ?? now)) / 1000);
    if (step === 0.05) start += now - last - 50;
    last = now;
    if (width && canvas.getBoundingClientRect().bottom > 0) draw((now - start) / 1000, step);
    requestAnimationFrame(frame);
  };

  resize();
  new ResizeObserver(resize).observe(canvas);
  document.addEventListener("ksbh:done", () => {
    doneAt = still ? 0 : (last - start) / 1000;
    if (still && width) draw(60, 0);
  });
  if (still) return;

  const place = (event) => {
    const box = canvas.getBoundingClientRect();
    pointer.x = event.clientX - box.left;
    pointer.y = event.clientY - box.top;
    if (!pointer.inside) {
      pointer.followX = pointer.x;
      pointer.followY = pointer.y;
    }
    pointer.inside = pointer.y < height;
  };
  addEventListener("pointermove", place, { passive: true });
  addEventListener("pointerdown", (event) => {
    place(event);
    if (pointer.inside && last) rings.push({ x: pointer.x, y: pointer.y, start: (last - start) / 1000 });
    if (event.pointerType !== "mouse") pointer.inside = false;
  }, { passive: true });
  document.documentElement.addEventListener("pointerleave", () => (pointer.inside = false));
  requestAnimationFrame(frame);
})();
