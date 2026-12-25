/* The pictures of the galaxy map: sprites, galactic haze, nebulae and background stars. They are painted by
 * code, so the map needs no image files, and a game always gets the same ones. Defines window.galaxyArt.
 */
(function () {
  "use strict";

  function newCanvas(width, height) {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }

  // Frees the memory of a canvas now, not at the next garbage collection.
  function freeCanvas(canvas) {
    if (canvas) canvas.width = canvas.height = 0;
  }

  function hashText(text) {
    let hash = 2166136261;
    for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 16777619);
    return hash >>> 0;
  }

  // A random number generator with a seed (mulberry32).
  function randomNumbers(seed) {
    let state = seed >>> 0;
    return () => {
      state = (state + 0x6d2b79f5) >>> 0;
      let t = Math.imul(state ^ (state >>> 15), state | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  // Smooth noise between 0 and 1, the sum of several octaves.
  function noise(seed) {
    const SIZE = 256;
    const random = randomNumbers(seed);
    const values = Float32Array.from({ length: SIZE * SIZE }, random);
    const at = (x, y) => values[(y & (SIZE - 1)) * SIZE + (x & (SIZE - 1))];
    const smooth = (t) => t * t * (3 - 2 * t);
    const single = (x, y) => {
      const [x0, y0] = [Math.floor(x), Math.floor(y)];
      const [tx, ty] = [smooth(x - x0), smooth(y - y0)];
      const top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
      const bottom = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
      return top + (bottom - top) * ty;
    };
    return (x, y, octaves) => {
      let sum = 0, total = 0, frequency = 1;
      for (let k = 0; k < octaves; k++) {
        const weight = 0.5 ** (k + 1);
        sum += weight * single(x * frequency + 17.3 * k, y * frequency - 9.1 * k);
        total += weight;
        frequency *= 2.03;
      }
      return sum / total;
    };
  }

  function mix(color, other, t) {
    return color.map((v, k) => Math.round(v + (other[k] - v) * t));
  }

  // Colors and relative sizes of the stars.
  const STARS = {
    b: { color: [150, 175, 255], scale: 1.3, flare: true },
    a: { color: [200, 215, 255], scale: 1.15, flare: true },
    f: { color: [245, 245, 255], scale: 1.05 },
    g: { color: [255, 228, 160], scale: 1 },
    k: { color: [255, 186, 110], scale: 0.95 },
    m: { color: [255, 120, 85], scale: 0.85 },
    m_giant: { color: [255, 95, 65], scale: 1.55 },
    t: { color: [200, 105, 150], scale: 0.65 },
    neutron: { color: [150, 240, 255], scale: 0.75, flare: true, ring: true },
    pulsar: { color: [110, 195, 255], scale: 0.85, flare: true, beam: true },
    black_hole: { color: [255, 190, 120], scale: 1 },
    rift: { color: [120, 80, 255], scale: 1.4, flare: true, ring: true },
    toxoid: { color: [175, 255, 90], scale: 1.1 },
  };
  for (const star of Object.values(STARS)) {
    star.color = mix(star.color, [235, 235, 235], 0.3);
    star.bright = mix(star.color, [255, 255, 255], 0.4);
  }
  // ---------------------------------------------------------------- sprites
  const alpha = ([r, g, b], a) => `rgba(${r},${g},${b},${a})`;

  function radialGradient(ctx, inner, outer, stops) {
    const gradient = ctx.createRadialGradient(0, 0, inner, 0, 0, outer);
    for (const [at, color] of stops) gradient.addColorStop(at, color);
    return gradient;
  }

  // Each painter draws in a square from (-1, -1) to (1, 1).
  const PAINTERS = {
    glow(ctx, color) {
      const stops = [[0, 1], [0.08, 0.75], [0.25, 0.28], [0.55, 0.07], [1, 0]];
      ctx.fillStyle = radialGradient(ctx, 0, 1, stops.map(([at, a]) => [at, alpha(color, a)]));
      ctx.fillRect(-1, -1, 2, 2);
    },
    flare(ctx, color) {
      for (const [x, y] of [[1, 0], [0, 1]]) {
        const gradient = ctx.createLinearGradient(-x, -y, x, y);
        gradient.addColorStop(0, alpha(color, 0));
        gradient.addColorStop(0.5, alpha(color, 0.9));
        gradient.addColorStop(1, alpha(color, 0));
        ctx.fillStyle = gradient;
        ctx.beginPath();
        ctx.moveTo(-x, -y);
        ctx.lineTo(0.034 * y, -0.034 * x);
        ctx.lineTo(x, y);
        ctx.lineTo(-0.034 * y, 0.034 * x);
        ctx.fill();
      }
    },
    ring(ctx, color) {
      ctx.beginPath();
      ctx.arc(0, 0, 0.78, 0, 2 * Math.PI);
      for (const [width, a] of [[0.08, 0.95], [0.19, 0.25]]) {
        ctx.lineWidth = width;
        ctx.strokeStyle = alpha(color, a);
        ctx.stroke();
      }
    },
    halo(ctx, color) {
      ctx.fillStyle = radialGradient(ctx, 0.55, 1, [[0, alpha(color, 0)], [0.55, alpha(color, 0.9)], [1, alpha(color, 0)]]);
      ctx.fillRect(-1, -1, 2, 2);
    },
    // the two jets of a pulsar
    beam(ctx, color) {
      ctx.rotate(-0.5);
      for (const y of [-1, 1]) {
        const gradient = ctx.createLinearGradient(0, 0, 0, y);
        gradient.addColorStop(0, alpha(color, 0.95));
        gradient.addColorStop(1, alpha(color, 0));
        ctx.fillStyle = gradient;
        ctx.beginPath();
        ctx.moveTo(0, 0);
        ctx.lineTo(-0.16, y);
        ctx.lineTo(0.16, y);
        ctx.fill();
      }
    },
    capital(ctx, color) {
      ctx.fillStyle = alpha(color, 1);
      ctx.beginPath();
      for (let k = 0; k < 8; k++) {
        const r = k % 2 ? 0.28 : 0.95;
        ctx.lineTo(r * Math.sin((k * Math.PI) / 4), -r * Math.cos((k * Math.PI) / 4));
      }
      ctx.fill();
    },
    // the icon of a starbase
    starbase(ctx, color) {
      ctx.fillStyle = ctx.strokeStyle = alpha(color, 1);
      ctx.lineWidth = 0.14;
      ctx.beginPath();
      ctx.ellipse(0, 0.05, 0.86, 0.3, 0, 0, 2 * Math.PI);
      ctx.stroke();
      ctx.beginPath();
      for (const [x, y] of [[0, -0.95], [0.26, -0.1], [0.26, 0.35], [0, 0.95], [-0.26, 0.35], [-0.26, -0.1]]) ctx.lineTo(x, y);
      ctx.fill();
    },
    // the level of a starbase, from 1 to 4
    ...Object.fromEntries(
      [1, 2, 3, 4].map((level) => [
        `level${level}`,
        (ctx, color) => {
          ctx.strokeStyle = alpha(color, 1);
          ctx.lineWidth = 0.21;
          for (let k = 0; k < level; k++) {
            const y = 0.24 * (level - 1) - 0.48 * k;
            ctx.beginPath();
            ctx.moveTo(-0.7, y + 0.2);
            ctx.lineTo(0, y - 0.2);
            ctx.lineTo(0.7, y + 0.2);
            ctx.stroke();
          }
        },
      ])
    ),
    colony(ctx, color) {
      ctx.fillStyle = ctx.strokeStyle = alpha(color, 1);
      ctx.beginPath();
      ctx.arc(0, 0, 0.42, 0, 2 * Math.PI);
      ctx.fill();
      ctx.lineWidth = 0.15;
      ctx.beginPath();
      ctx.arc(0, 0, 0.76, 0, 2 * Math.PI);
      ctx.stroke();
    },
    structure(ctx, color) {
      ctx.strokeStyle = alpha(color, 1);
      ctx.lineWidth = 0.22;
      for (let k = 0; k < 3; k++) {
        ctx.beginPath();
        ctx.arc(0, 0, 0.78, (2 * k * Math.PI) / 3 + 0.2, (2 * (k + 1) * Math.PI) / 3 - 0.2);
        ctx.stroke();
      }
      ctx.fillStyle = alpha(color, 1);
      ctx.beginPath();
      ctx.arc(0, 0, 0.26, 0, 2 * Math.PI);
      ctx.fill();
    },
    gate(ctx, color) {
      ctx.strokeStyle = alpha(color, 0.95);
      ctx.lineWidth = 0.11;
      ctx.beginPath();
      for (let k = 0; k < 6; k++) ctx.lineTo(0.8 * Math.cos((k * Math.PI) / 3), 0.8 * Math.sin((k * Math.PI) / 3));
      ctx.closePath();
      ctx.stroke();
    },
    blackHole(ctx) {
      ctx.rotate(0.35);
      ctx.fillStyle = radialGradient(ctx, 0.2, 1, [[0, "rgba(160,120,255,0)"], [0.35, "rgba(150,110,255,0.35)"], [1, "rgba(80,40,160,0)"]]);
      ctx.beginPath();
      ctx.arc(0, 0, 1, 0, 2 * Math.PI);
      ctx.fill();
      // the accretion disc, brighter on the side that moves towards us
      ctx.save();
      ctx.scale(1, 0.42);
      ctx.beginPath();
      ctx.arc(0, 0, 0.86, 0, 2 * Math.PI);
      ctx.fillStyle = radialGradient(ctx, 0.26, 0.86, [
        [0, "rgba(255,250,230,1)"],
        [0.25, "rgba(255,196,110,0.95)"],
        [0.6, "rgba(230,110,40,0.55)"],
        [1, "rgba(160,40,20,0)"],
      ]);
      ctx.fill();
      ctx.restore();
      ctx.globalCompositeOperation = "source-atop";
      const shade = ctx.createLinearGradient(-1, 0, 1, 0);
      shade.addColorStop(0, "rgba(255,255,255,0.3)");
      shade.addColorStop(0.5, "rgba(255,255,255,0)");
      shade.addColorStop(1, "rgba(0,0,0,0.35)");
      ctx.fillStyle = shade;
      ctx.fillRect(-1, -1, 2, 2);
      ctx.globalCompositeOperation = "source-over";
      ctx.beginPath();
      ctx.arc(0, 0, 0.24, 0, 2 * Math.PI);
      ctx.fillStyle = "#000";
      ctx.fill();
      ctx.lineWidth = 0.04;
      ctx.strokeStyle = "rgba(255,225,170,0.9)";
      ctx.stroke();
    },
  };

  // A sprite in a color, in a resolution for a size of `px` device pixels. Glows are smooth and need little.
  const sprites = new Map();
  function sprite(name, color, px) {
    const size = Math.min(name === "glow" ? 64 : 256, Math.max(16, 2 ** Math.ceil(Math.log2(px))));
    const key = `${name},${color},${size}`;
    let canvas = sprites.get(key);
    if (!canvas) {
      canvas = newCanvas(size, size);
      const ctx = canvas.getContext("2d");
      ctx.setTransform(size / 2, 0, 0, size / 2, size / 2, size / 2);
      PAINTERS[name](ctx, color);
      sprites.set(key, canvas);
    }
    return canvas;
  }

  // ---------------------------------------------------------------- textures
  // Haze and nebulae are light on black, to be drawn with "lighter". Transparent pictures would show steps
  // when magnified.
  function paintPixels(width, height, colorAt) {
    const canvas = newCanvas(width, height);
    const ctx = canvas.getContext("2d");
    const image = ctx.createImageData(width, height);
    for (let y = 0, i = 0; y < height; y++) {
      for (let x = 0; x < width; x++, i += 4) {
        const [r, g, b] = colorAt(x, y);
        image.data[i] = r;
        image.data[i + 1] = g;
        image.data[i + 2] = b;
        image.data[i + 3] = 255;
      }
    }
    ctx.putImageData(image, 0, 0);
    return canvas;
  }

  // The glow of the unresolved stars. It follows the systems, so every galaxy shape has its own.
  // Returns {image, x0, y0, x1, y1}, the corners in map coordinates.
  function galacticHaze({ xs, ys, radius }, seed) {
    const WIDTH = 480;
    const pad = 4 * radius;
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity, near = Infinity, far = 1;
    for (let i = 0; i < xs.length; i++) {
      x0 = Math.min(x0, xs[i] - pad);
      x1 = Math.max(x1, xs[i] + pad);
      y0 = Math.min(y0, ys[i] - pad);
      y1 = Math.max(y1, ys[i] + pad);
      near = Math.min(near, Math.hypot(xs[i], ys[i]));
      far = Math.max(far, Math.hypot(xs[i], ys[i]));
    }
    const scale = WIDTH / (x1 - x0);
    const height = Math.max(1, Math.round((y1 - y0) * scale));
    const canvas = newCanvas(WIDTH, height);
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    ctx.fillRect(0, 0, WIDTH, height);
    ctx.globalCompositeOperation = "lighter";
    const light = (x, y, r, stops) => {
      ctx.setTransform(r * scale, 0, 0, r * scale, (x - x0) * scale, (y1 - y) * scale);
      ctx.fillStyle = radialGradient(ctx, 0, 1, stops);
      ctx.fillRect(-1, -1, 2, 2);
    };
    for (let i = 0; i < xs.length; i++) {
      // warm in the middle of the galaxy, blue in the outer arms
      const t = Math.hypot(xs[i], ys[i]) / far;
      const color = [230 - 120 * t, 190 - 50 * t, 160 + 70 * t].map(Math.round);
      light(xs[i], ys[i], 2.4 * radius, [[0, alpha(color, 0.06)], [1, alpha(color, 0)]]);
    }
    light(0, 0, Math.max(1.1 * near, 0.18 * far), [
      [0, "rgba(255,240,215,0.42)"],
      [0.2, "rgba(255,205,160,0.2)"],
      [0.6, "rgba(170,120,150,0.05)"],
      [1, "rgba(80,60,140,0)"],
    ]);

    // dust makes it streaky
    const smooth = ctx.getImageData(0, 0, WIDTH, height).data;
    freeCanvas(canvas);
    const dust = noise(seed);
    const image = paintPixels(WIDTH, height, (x, y) => {
      const density = Math.min(1, Math.max(0, (dust((5 * x) / WIDTH, (5 * y) / WIDTH, 5) - 0.3) * 2.2));
      const k = 0.25 + 1.5 * density ** 1.5;
      const i = 4 * (y * WIDTH + x);
      return [smooth[i] * k, smooth[i + 1] * k, smooth[i + 2] * k];
    });
    return { image, x0, y0, x1, y1 };
  }

  const NEBULA_COLORS = [
    [[140, 60, 220], [235, 80, 170]],
    [[40, 150, 220], [90, 230, 200]],
    [[220, 70, 90], [255, 160, 90]],
    [[70, 90, 230], [170, 110, 255]],
    [[40, 170, 150], [150, 120, 240]],
  ].map((pair) =>
    pair.map((color) => {
      const grey = (color[0] + color[1] + color[2]) / 3;
      return color.map((v) => Math.round(v + 0.3 * (grey - v)));
    })
  );

  const nebulaColor = (name) => NEBULA_COLORS[hashText(name) % NEBULA_COLORS.length][1];

  function nebulaCloud(name) {
    const SIZE = 192;
    const seed = hashText(name);
    const random = randomNumbers(seed);
    const [first, second] = NEBULA_COLORS[seed % NEBULA_COLORS.length];
    const density = noise(seed);
    const warp = noise(seed ^ 0x5bd1e995);
    const [ox, oy] = [50 * random(), 50 * random()];
    return paintPixels(SIZE, SIZE, (x, y) => {
      const [u, v] = [x / SIZE - 0.5, y / SIZE - 0.5];
      const fade = 1 - 4 * (u * u + v * v);
      if (fade <= 0) return [0, 0, 0];
      // noise at places that are moved by other noise looks like filaments
      const wx = warp(3 * u + ox, 3 * v + oy, 3) - 0.5;
      const wy = warp(3 * u + oy + 7, 3 * v + ox, 3) - 0.5;
      const d = Math.max(0, density(3.2 * u + 1.6 * wx + ox, 3.2 * v + 1.6 * wy + oy, 6) - 0.36) * 2.4 * fade;
      const light = Math.min(1, 2.2 * d * d);
      const mix = Math.min(1, Math.max(0, 1.2 * (wx + 0.5)));
      return first.map((c, k) => light * (c + (second[k] - c) * mix));
    });
  }

  // Stars of the galaxy that have no system: groups of the same look, {color, size, points: flat x, y}.
  function dustStars({ xs, ys, radius }, seed) {
    const random = randomNumbers(seed ^ 0x9e3779b9);
    const gauss = () => Math.sqrt(-2 * Math.log(1 - random())) * Math.cos(2 * Math.PI * random());
    const tints = [[255, 255, 255], [200, 215, 255], [255, 230, 200], [255, 210, 170], [180, 200, 255]];
    const groups = tints.flatMap((tint) =>
      [[0.09, 0.8], [0.16, 1.1], [0.3, 1.5]].map(([a, size]) => ({ color: alpha(tint, a), size, points: [] }))
    );
    const count = xs.length ? Math.min(4000, 5 * xs.length) : 0;
    for (let k = 0; k < count; k++) {
      const i = Math.floor(random() * xs.length);
      const spread = radius * (0.6 + 1.6 * random());
      const look = Math.floor(3 * random() ** 2); // most are faint
      groups[3 * Math.floor(tints.length * random()) + look].points.push(
        xs[i] + spread * gauss(),
        ys[i] + spread * gauss()
      );
    }
    return groups;
  }

  // All dust stars in one picture for the view of the whole galaxy, with `scale` pixels per map unit.
  function dustPicture(groups, { x0, y0, x1, y1 }, scale, dotScale) {
    const canvas = newCanvas(Math.ceil((x1 - x0) * scale), Math.ceil((y1 - y0) * scale));
    const ctx = canvas.getContext("2d");
    ctx.globalCompositeOperation = "lighter";
    for (const { color, size, points } of groups) {
      ctx.fillStyle = color;
      const width = size * dotScale;
      for (let k = 0; k < points.length; k += 2) {
        ctx.fillRect((points[k] - x0) * scale - width / 2, (y1 - points[k + 1]) * scale - width / 2, width, width);
      }
    }
    return canvas;
  }

  // The stars far behind the galaxy: tiles that repeat, in layers that follow the map at different speeds.
  // Their sizes differ, so that the repetition does not show.
  function backgroundStars(seed, dpr) {
    const random = randomNumbers(seed);
    return [[613, 0.03], [491, 0.055], [757, 0.09]].map(([size, speed], layer) => {
      const tile = newCanvas(Math.round(size * dpr), Math.round(size * dpr));
      const ctx = tile.getContext("2d");
      const count = Math.round((size * size) / (layer < 2 ? 3300 : 14000));
      for (let k = 0; k < count; k++) {
        const tint = random() < 0.15 ? [200, 215, 255] : random() < 0.1 ? [255, 220, 190] : [255, 255, 255];
        const r = (layer < 2 ? 0.5 + 0.4 * random() : 0.8 + 0.6 * random()) * dpr;
        ctx.fillStyle = alpha(tint, 0.08 + 0.3 * random());
        ctx.beginPath();
        ctx.arc(r + random() * (tile.width - 2 * r), r + random() * (tile.height - 2 * r), r, 0, 2 * Math.PI);
        ctx.fill();
      }
      return { tile, speed };
    });
  }

  window.galaxyArt = {
    newCanvas,
    freeCanvas,
    hashText,
    randomNumbers,
    mix,
    STARS,
    sprite,
    galacticHaze,
    nebulaCloud,
    nebulaColor,
    dustStars,
    dustPicture,
    backgroundStars,
  };
})();
