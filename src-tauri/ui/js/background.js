// Animates the theme background. The still image in shell.css stays behind it and is the fallback.
const VERTEX_SHADER = `#version 300 es
void main() {
  vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4.0 - 1.0;
  gl_Position = vec4(corner, 0.0, 1.0);
}`;

const FRAGMENT_SHADER = `#version 300 es
precision highp float;
uniform sampler2D art;
uniform sampler2D mask; // Red: the night islands. Green: the day landscape. Blue: each island's pace.
uniform sampler2D sky;  // The night art without its islands.
uniform vec2 size;
uniform float time;
uniform float charge; // 0 to 1 while Play is hovered.
uniform float wave;   // Seconds since Play was pressed.
uniform bool night;
out vec4 color;

const float ASPECT = 16.0 / 9.0;

float random(vec2 cell) {
  vec3 p = fract(vec3(cell.xyx) * .1031);
  p += dot(p, p.yzx + 33.33);
  return fract((p.x + p.y) * p.z);
}
float noise(vec2 p) {
  vec2 cell = floor(p), f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(mix(random(cell), random(cell + vec2(1, 0)), f.x), mix(random(cell + vec2(0, 1)), random(cell + vec2(1, 1)), f.x), f.y);
}
float clouds(vec2 p) {
  return noise(p) * .55 + noise(p * 2.1 + 7.3) * .3 + noise(p * 4.3 + 3.1) * .15;
}

// Embers that rise at night, snow that falls by day. The first layer is close and out of focus.
float specks(vec2 p, float speed) {
  float light = 0.0;
  for (float layer = 0.0; layer < 4.0; layer++) {
    vec2 q = p * (3.5 + layer * 5.0) + layer * 17.0;
    q.y += time * speed * (1.0 + layer * .4);
    q.x += sin(q.y * .5 + layer * 2.0) * .4;
    vec2 cell = floor(q);
    float seed = random(cell);
    vec2 center = .25 + .5 * vec2(random(cell + 5.2), random(cell + 9.7));
    float radius = layer == 0.0 ? .1 : .025 + .035 * random(cell + 3.3);
    float flicker = .6 + .4 * sin(time * (1.0 + seed * 3.0) + seed * 40.0);
    light += step(.62, seed) * smoothstep(radius, 0.0, distance(fract(q), center)) * flicker * (layer == 0.0 ? .3 : 1.0);
  }
  return light;
}

// Moves the sky along a direction forever, by blending two copies that take turns resetting.
vec3 flow(vec2 uv, vec2 direction) {
  float phase = fract(time * .05);
  float other = fract(phase + .5);
  return mix(texture(sky, uv - direction * (phase - .5)).rgb, texture(sky, uv - direction * (other - .5)).rgb, abs(phase * 2.0 - 1.0));
}

float meteor(vec2 p, float slot) {
  float clock = time * .09 + slot * .37;
  float seed = floor(clock) + slot * 31.0;
  vec2 direction = normalize(vec2(-1.0, .45 + .5 * random(vec2(seed, 1.0))));
  vec2 q = p - vec2(.9 + .9 * random(vec2(seed, 2.0)), -.05);
  float behind = fract(clock) * 7.0 - dot(q, direction);
  float side = abs(dot(q, vec2(-direction.y, direction.x)));
  return step(0.0, behind) * exp(-behind * 6.0) * smoothstep(.0045, 0.0, side) + exp(-length(vec2(behind, side)) * 90.0);
}

// The wave that Play sends through the scene.
float shockwave(float radius) {
  return exp(-pow((radius - wave * 1.5) * 9.0, 2.0)) * exp(-wave * 1.3);
}

vec3 nightScene(vec2 uv) {
  const vec2 MOON = vec2(.779 * ASPECT, .0625);
  vec2 p = uv * vec2(ASPECT, 1.0);
  vec2 fromMoon = p - MOON;
  float distanceToMoon = length(fromMoon);
  float moon = distanceToMoon / .323;
  float angle = atan(fromMoon.y, fromMoon.x);
  float inside = smoothstep(.93, .8, moon);
  float outside = smoothstep(1.08, 1.35, moon);
  float push = shockwave(distanceToMoon);
  vec2 bend = fromMoon / max(distanceToMoon, .01) * push * .03;

  vec2 drift = vec2(.026, -.008) + (vec2(noise(p * 3.0), noise(p * 3.0 + 40.0)) - .5) * .05;
  vec2 swirl = vec2(-fromMoon.y, fromMoon.x) * .22 + (vec2(noise(p * 9.0), noise(p * 9.0 + 20.0)) - .5) * .05;
  vec3 scene = flow(uv - bend, drift * outside + swirl * inside);

  float pulse = .5 + .5 * sin(time * .7) + charge;
  float vein = pow(1.0 - abs(2.0 * clouds(p * 5.0 + vec2(time * .05, -time * .08)) - 1.0), 14.0);
  scene *= 1.0 + inside * ((.1 + .35 * pulse) * noise(p * 7.0 + time * .25) - .16);
  scene += vec3(1.0, .35, .3) * inside * vein * (.25 + .5 * pulse);
  float ray = noise(vec2(angle * 7.0, time * .18)) * noise(vec2(angle * 17.0, 9.0 - time * .12));
  scene += vec3(1.0, .55, .75) * exp(-max(moon - 1.0, 0.0) * 2.2) * smoothstep(.95, 1.05, moon) * (ray * (.4 + charge * .5) + pulse * .07);
  scene += vec3(1.0, .8, .6) * (meteor(p, 0.0) + meteor(p, 1.0)) * smoothstep(.95, 1.1, moon);

  // The islands float in front, each at its own pace.
  float island = texture(mask, uv).b;
  vec2 islandUv = uv - bend * .5;
  islandUv.y += sin(time * .55 + island * 20.0) * (.0025 + island * .007);
  vec3 rock = texture(art, islandUv).rgb;
  float lava = smoothstep(.18, .6, rock.r - rock.b);
  rock *= 1.0 + lava * (noise(islandUv * vec2(14.0, 8.0) + vec2(0.0, time * .35)) * 1.1 - .3 + charge * .5);
  scene = mix(scene, rock, smoothstep(.4, .8, texture(mask, islandUv).r));

  scene += vec3(1.0, .6, .4) * push * .55;
  return scene + vec3(1.0, .5, .18) * specks(uv * vec2(ASPECT, 1.0), .5) * smoothstep(.05, .8, uv.y) * (1.0 + charge);
}

vec3 dayScene(vec2 uv) {
  vec2 fromCastle = uv * vec2(ASPECT, 1.0) - vec2(.475 * ASPECT, .4);
  float push = shockwave(length(fromCastle));
  uv -= fromCastle / max(length(fromCastle), .01) * push * .02;
  vec2 p = uv * vec2(ASPECT, 1.0);
  float tree = smoothstep(.21, .05, uv.x) * smoothstep(.62, .45, uv.y);
  uv.x += sin(time * .8 + uv.y * 8.0) * .0022 * tree;
  vec3 scene = texture(art, uv).rgb;
  float open = 1.0 - texture(mask, uv).g;
  scene += vec3(.9, .95, 1.0) * open * smoothstep(.45, .85, clouds(p * vec2(1.6, 4.0) + vec2(-time * .012, 0.0))) * .22;
  scene += vec3(.45, .85, 1.0) * open * exp(-length(fromCastle) * 2.5) * (.12 + .06 * sin(time * .7) + charge * .3);
  float mist = smoothstep(.5, .72, uv.y) * smoothstep(.95, .78, uv.y);
  scene = mix(scene, vec3(.72, .79, .92), mist * smoothstep(.35, .8, clouds(p * vec2(2.2, 5.0) + vec2(time * .025, time * .006))) * .5);
  float torch = smoothstep(.2, .45, scene.r - scene.b) * smoothstep(.79, .77, uv.y);
  scene *= 1.0 + torch * (noise(vec2(time * 5.0, floor(uv.y * 12.0))) - .4 + charge) * .9;
  return scene + vec3(.6, .9, 1.0) * push * .5 + vec3(.9, .96, 1.0) * specks(p, -.14) * .5;
}

void main() {
  // Same framing as the still image: cover, centered.
  vec2 pixel = vec2(gl_FragCoord.x, size.y - gl_FragCoord.y) - size * .5;
  vec2 uv = pixel / max(size.x / ASPECT, size.y) / vec2(ASPECT, 1.0) + .5;
  color = vec4(night ? nightScene(uv) : dayScene(uv), 1.0);
}`;

const canvas = document.querySelector('#background');
const play = document.querySelector('#home-primary');
const stillPreferred = matchMedia('(prefers-reduced-motion: reduce)');

async function loadImage(source) {
  const image = new Image();
  image.src = source;
  await image.decode();
  return image;
}

function createScene(gl) {
  const program = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX_SHADER], [gl.FRAGMENT_SHADER, FRAGMENT_SHADER]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  const uniform = Object.fromEntries(['art', 'mask', 'sky', 'size', 'time', 'charge', 'wave', 'night'].map(name => [name, gl.getUniformLocation(program, name)]));
  gl.uniform1i(uniform.mask, 1);
  gl.uniform1i(uniform.sky, 2);
  [0, 1, 2].forEach(unit => {
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.MIRRORED_REPEAT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.MIRRORED_REPEAT);
  });
  return uniform;
}

function setTexture(gl, unit, image) {
  gl.activeTexture(gl.TEXTURE0 + unit);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
  gl.generateMipmap(gl.TEXTURE_2D);
}

async function animateBackground() {
  // Without a real GPU the still image looks better than a slow animation.
  const gl = canvas.getContext('webgl2', { alpha:false, antialias:false, failIfMajorPerformanceCaveat:true });
  const uniform = gl && createScene(gl);
  if (!uniform) return;
  setTexture(gl, 1, await loadImage('assets/background-mask.png'));
  setTexture(gl, 2, await loadImage('assets/background-night-sky.jpg'));

  let time = 0;
  let previous = 0;
  let request = 0;
  let theme = null;
  let charge = 0;
  let wave = 10;

  function draw(now) {
    const elapsed = Math.min(now - previous, 100) / 1000;
    previous = now;
    time += elapsed;
    wave += elapsed;
    charge += (Number(play.matches(':hover:not(:disabled)')) - charge) * (1 - Math.exp(-elapsed * 3));
    gl.uniform1f(uniform.time, time);
    gl.uniform1f(uniform.wave, wave);
    gl.uniform1f(uniform.charge, charge);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    request = requestAnimationFrame(draw);
  }
  function stop() {
    cancelAnimationFrame(request);
    request = 0;
  }
  function start() {
    if (request || !theme || stillPreferred.matches || !document.hasFocus()) return;
    request = requestAnimationFrame(draw);
    canvas.setAttribute('data-ready', '');
  }
  function resize() {
    canvas.width = canvas.clientWidth * devicePixelRatio;
    canvas.height = canvas.clientHeight * devicePixelRatio;
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.uniform2f(uniform.size, canvas.width, canvas.height);
  }
  async function showTheme() {
    const next = document.body.dataset.theme;
    stop();
    theme = null;
    canvas.removeAttribute('data-ready');
    const image = await loadImage(`assets/background-${next === 'dark' ? 'night' : 'day'}.png`);
    if (next !== document.body.dataset.theme) return;
    setTexture(gl, 0, image);
    gl.uniform1i(uniform.night, Number(next === 'dark'));
    theme = next;
    start();
  }

  resize();
  addEventListener('resize', resize);
  play.addEventListener('click', () => { wave = 0; });
  // Leave the GPU to the game while the launcher is in the background.
  addEventListener('blur', stop);
  addEventListener('focus', start);
  canvas.addEventListener('webglcontextlost', () => {
    stop();
    theme = null;
    canvas.removeAttribute('data-ready');
  });
  new MutationObserver(showTheme).observe(document.body, { attributeFilter:['data-theme'] });
  await showTheme();
}

for (const type of ['blur', 'focus']) addEventListener(type, () => document.body.toggleAttribute('data-idle', type === 'blur'));
addEventListener('load', () => animateBackground().catch(() => {}));
