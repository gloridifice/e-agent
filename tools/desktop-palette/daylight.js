// Deterministic, offline daylight palette. All channels at the boundary are 8-bit sRGB.
const Daylight = (() => {
  'use strict';

  // Native crates/e-native-ui/assets/themes/ferra.toml [colors], in file order.
  const ferra = {
    background: '#1B1A1D', panel: '#232225', surface: '#302E32', border: '#49444A',
    text: '#E8E5E9', text_secondary: '#ABA5AF', text_muted: '#827B86',
    accent: '#FFBC96', link: '#FECDB2', link_hover: '#FFA07A', hover: '#3E393F', active: '#484248',
    success: '#B1CF99', warning: '#F5D76E', error: '#F28088', message: '#DEDADE',
    message_secondary: '#A09AA5', message_user: '#373438', message_user_text: '#F1EDF0',
    mist: '#D1D1E0', rose: '#F6B6C9', activity: '#4D424B', activity_detail: '#6F5D63',
    diff_added: '#AED2A2', diff_removed: '#EF949B'
  };

  const linear = v => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  const gamma = v => v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055;
  const rad = Math.PI / 180;
  const rgb = hex => hex.slice(1).match(/../g).map(n => parseInt(n, 16));
  const hex = color => '#' + color.map(v => v.toString(16).padStart(2, '0')).join('').toUpperCase();
  const mix = (a, b, t) => a.map((v, i) => Math.round(v * (1 - t) + b[i] * t));
  function luminance(color) {
    return 0.2126 * linear(color[0] / 255) + 0.7152 * linear(color[1] / 255) + 0.0722 * linear(color[2] / 255);
  }
  function contrast(a, b) {
    const x = luminance(a), y = luminance(b);
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  }

  // D65 OKLab matrices: https://bottosson.github.io/posts/oklab/
  function oklch(color) {
    const [r, g, b] = color.map(n => linear(n / 255));
    const l = Math.cbrt(0.4122214708*r + 0.5363325363*g + 0.0514459929*b);
    const m = Math.cbrt(0.2119034982*r + 0.6806995451*g + 0.1073969566*b);
    const s = Math.cbrt(0.0883024619*r + 0.2817188376*g + 0.6299787005*b);
    const L = 0.2104542553*l + 0.7936177850*m - 0.0040720468*s;
    const a = 1.9779984951*l - 2.4285922050*m + 0.4505937099*s;
    const B = 0.0259040371*l + 0.7827717662*m - 0.8086757660*s;
    return {L, C: Math.hypot(a, B), h: (Math.atan2(B, a) / rad + 360) % 360};
  }
  function linearRGB(L, C, h) {
    const a = C * Math.cos(h * rad), b = C * Math.sin(h * rad);
    const l = (L + 0.3963377774*a + 0.2158037573*b) ** 3;
    const m = (L - 0.1055613458*a - 0.0638541728*b) ** 3;
    const s = (L - 0.0894841775*a - 1.2914855480*b) ** 3;
    return [4.0767416621*l - 3.3077115913*m + 0.2309699292*s,
           -1.2684380046*l + 2.6097574011*m - 0.3413193965*s,
           -0.0041960863*l - 0.7034186147*m + 1.7076147010*s];
  }
  const inGamut = v => v >= -1e-9 && v <= 1 + 1e-9;
  function upperBound(upper, valid) {
    let lower = 0;
    for (let i = 0; i < 16; i++) {
      const mid = (lower + upper) / 2;
      if (valid(mid)) lower = mid;
      else upper = mid;
    }
    return lower;
  }
  // Reduce chroma on a constant-L, constant-h ray, never clip individual RGB channels.
  function sRGB(L, C, h, fraction = 1) {
    const limit = linearRGB(L, C, h).every(inGamut) ? C :
      upperBound(C, x => linearRGB(L, x, h).every(inGamut));
    return linearRGB(L, limit * fraction, h).map(v => Math.round(gamma(v) * 255));
  }
  function solveInk(atLightness, background, ratio) {
    // Quantize inside the search: the returned hex, not a floating-point precursor, must pass.
    const L = upperBound(1, lightness => {
      const ink = atLightness(lightness);
      return (luminance(background(ink)) + 0.05) >= ratio * (luminance(ink) + 0.05);
    });
    return atLightness(L);
  }

  const seed = Object.fromEntries(Object.entries(ferra).map(([k, v]) => [k, oklch(rgb(v))]));
  const surfaces = ['panel', 'background', 'surface', 'message_user', 'hover', 'active', 'border'];
  const inks = ['text', 'message', 'message_user_text', 'text_secondary', 'message_secondary',
                'text_muted', 'activity_detail', 'activity', 'mist'];
  const brand = ['accent', 'link', 'link_hover'];
  const signals = ['success', 'warning', 'error', 'diff_added', 'diff_removed', 'rose'];
  const step = seed.panel.L - seed.background.L;
  const depth = key => Math.abs(seed[key].L - seed.panel.L) / step;
  const rank = key => (seed[key].L - seed.activity.L) / (seed.message.L - seed.activity.L);

  function generate(p) {
    const c = {}, ratios = {}, pairs = {}, targets = {};
    const tint = (L, scale = 1) => sRGB(L, Math.abs(p.warmth) * scale / 1000, p.warmth < 0 ? 286 : 106);
    let previous;
    for (const key of surfaces) {
      let L = (p.lightness - depth(key) * p.interval) / 100;
      let color = tint(L);
      // Ferra's border and active levels can collapse to the same 8-bit value.
      while (previous && luminance(color) >= luminance(previous) && L > 0) {
        L = Math.max(0, L - 0.001);
        color = tint(L);
      }
      c[key] = previous = color;
      pairs[key] = 'panel';
      ratios[key] = contrast(c[key], c.panel);
    }
    function ink(key, create, target, on = 'panel', under = () => c[on]) {
      c[key] = solveInk(create, under, target);
      targets[key] = target;
      pairs[key] = on;
      ratios[key] = contrast(c[key], under(c[key]));
    }
    // Interpolate log contrast using Ferra's foreground lightness ranks, not its dark-mode hexes.
    for (const key of inks) {
      const target = p.activity * (p.body / p.activity) ** rank(key);
      const create = key === 'mist' ? L => sRGB(L, seed.mist.C, seed.mist.h) : L => tint(L, 0.55);
      ink(key, create, target, key === 'message_user_text' ? 'message_user' : 'panel');
    }
    const hueShift = p.hue - seed.accent.h;
    const chromatic = (key, strength, shift = 0) => L => sRGB(L, 0.5, seed[key].h + shift, strength / 100);
    const inline = mix(c.panel, c.hover, 0.55);
    ink('accent', chromatic('accent', p.chroma, hueShift), p.emphasis, 'inline', () => inline);
    ink('link', chromatic('link', p.chroma * 0.9, hueShift), 5.6);
    ink('link_hover', chromatic('link_hover', p.chroma, hueShift), 4.5);
    for (const key of ['success', 'warning', 'error', 'rose']) {
      ink(key, chromatic(key, p.status), key === 'warning' ? 3.2 : 4.5);
    }
    for (const [key, alpha] of [['diff_added', 0.095], ['diff_removed', 0.10]]) {
      ink(key, chromatic(key, p.status), 4.5, 'diff', fg => mix(c.panel, fg, alpha));
    }
    const checks = [
      ...[...inks, ...brand, ...signals].map(key => ({
        key, on:pairs[key], ratio:ratios[key], min:key === 'warning' ? 3 : 4.5,
        target:targets[key], limited:ratios[key] + 1e-9 < targets[key]
      })),
      ...[['text', 'active', 4.5], ['text_secondary', 'hover', 4.5], ['message', 'background', 4.5],
          ['text', 'surface', 4.5], ['accent', 'active', 3], ['accent', 'panel', 4.5]].map(([key,on,min]) =>
        ({key, on, ratio:contrast(c[key],c[on]), min}))
    ];
    const roles = Object.keys(ferra).map(key => ({
      key, value:hex(c[key]), ...oklch(c[key]), ratio:ratios[key], on:pairs[key]
    }));
    return {roles, checks};
  }
  return {generate, ferra, surfaces, inks, brand, signals, depth};
})();
