import {
  AddEquation,
  BufferAttribute,
  BufferGeometry,
  CustomBlending,
  LineBasicMaterial,
  LineSegments,
  OneFactor,
  OneMinusSrcAlphaFactor,
  PerspectiveCamera,
  Points,
  Scene,
  ShaderMaterial,
  Vector2,
  Vector3,
  WebGLRenderer,
} from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { layout } from "./layout.js";

const FLIGHT = 700;
const CLOSE_UP = 26;
// Half the width of the ring around a failed test, as the shader draws it.
const RING = 1.4;
const ease = (t) => (t < 0.5 ? 4 * t ** 3 : 1 - (-2 * t + 2) ** 3 / 2);

const vertexShader = `
attribute float aStart, aEnd, aState, aIndex;
uniform float uNow, uStill, uFlash, uScale, uWave, uPicked, uBeat;
varying vec3 vColor; varying float vGlow, vRing;
const float CORE = 0.22;
void main() {
  vec4 seen = modelViewMatrix * vec4(position, 1.0);
  float ended = step(aEnd, uNow);
  float running = step(aStart, uNow) * (1.0 - ended);
  float fail = ended * step(1.5, aState);
  float flash = ended * exp(-(max(uNow - aEnd, 0.0) + uStill) / uFlash);
  float swell = exp(-pow((length(position) - uWave) / 4.0, 2.0));
  vec3 color = vec3(0.34);
  color = mix(color, vec3(0.92, 0.70, 0.03) * (0.75 + 0.35 * uBeat), running);
  color = mix(color, vec3(0.50, 0.78, 0.54), ended);
  color = mix(color, vec3(1.0, 0.22, 0.22), fail);
  vColor = color * (1.0 + (1.1 - 0.9 * fail) * flash + 0.7 * swell);
  vGlow = max(running * 0.5, ended * 0.22 + flash * 0.9 + swell * 0.5 + fail * 0.7);
  float picked = 1.0 - step(0.5, abs(aIndex - uPicked));
  vRing = max(fail, picked);
  float size = 0.62 + 0.25 * running + 0.7 * fail + 0.5 * flash + 0.25 * picked;
  gl_Position = projectionMatrix * seen;
  gl_PointSize = clamp(size * uScale / -seen.z / CORE, 7.0, 380.0);
}`;

const fragmentShader = `
varying vec3 vColor; varying float vGlow, vRing;
const float CORE = 0.22;
void main() {
  float r = length(gl_PointCoord - 0.5) * 2.0;
  float edge = fwidth(r);
  float core = 1.0 - smoothstep(CORE - edge, CORE + edge, r);
  float ring = vRing * (1.0 - smoothstep(edge, 2.5 * edge, abs(r - CORE * 1.9)));
  float glow = vGlow * pow(max(0.0, 1.0 - r), 2.6);
  float solid = max(core, ring * 0.9);
  if (solid + glow < 0.004) discard;
  vec2 across = (gl_PointCoord - 0.5) * 2.0 / CORE;
  float lit = mix(1.0, 0.62 + 0.5 * max(0.0, 1.0 - length(across - vec2(-0.35, -0.4)) * 0.62), core);
  gl_FragColor = vec4(vColor * (solid * lit + glow * (1.0 - core)), solid);
}`;

/** The seed heads: draws them when asked, and says whether something is still moving. */
export function createScene(canvas, labelBox, { calm, onMove }) {
  const renderer = new WebGLRenderer({ canvas, alpha: true, powerPreference: "low-power" });
  renderer.setClearColor(0, 0);
  const scene = new Scene();
  const camera = new PerspectiveCamera(45, 1, 1, 600);
  const controls = new OrbitControls(camera, canvas);
  Object.assign(controls, {
    enableDamping: !calm,
    dampingFactor: 0.08,
    enablePan: false,
    minDistance: 12,
    autoRotate: !calm,
    autoRotateSpeed: 0.35,
  });
  const uniforms = Object.fromEntries(
    ["uNow", "uStill", "uFlash", "uScale", "uWave", "uPicked", "uBeat"].map((name) => [
      name,
      { value: 0 },
    ]),
  );
  const material = new ShaderMaterial({
    uniforms,
    vertexShader,
    fragmentShader,
    transparent: true,
    depthWrite: false,
    depthTest: false,
    // A seed covers what is behind it, and its glow adds to it.
    blending: CustomBlending,
    blendEquation: AddEquation,
    blendSrc: OneFactor,
    blendDst: OneMinusSrcAlphaFactor,
  });
  const wood = new LineBasicMaterial({
    color: 0xffffff,
    transparent: true,
    opacity: 0.14,
    depthWrite: false,
  });

  let tests = [];
  let geometry;
  let drawn = [];
  let labels = [];
  let radius = 1;
  let flight;
  let stale = true;
  const size = { width: 1, height: 1 };
  // How far the middle of the picture lies from the middle of the canvas, in pixels.
  const aside = new Vector2();
  const point = new Vector3();

  function resize() {
    const ratio = Math.min(devicePixelRatio, 2);
    Object.assign(size, { width: innerWidth || 1, height: innerHeight || 1 });
    renderer.setPixelRatio(ratio);
    renderer.setSize(size.width, size.height, false);
    camera.aspect = size.width / size.height;
    lay();
    uniforms.uScale.value = (size.height * ratio) / (2 * Math.tan((camera.fov * Math.PI) / 360));
    for (const label of labels) label.width = label.element.offsetWidth;
  }

  function lay() {
    camera.setViewOffset(size.width, size.height, aside.x, aside.y, size.width, size.height);
    stale = true;
  }

  function homePlace() {
    const half = Math.tan((camera.fov * Math.PI) / 360);
    // On a tall screen the width decides, and the outermost seeds may leave it.
    const reach = (radius / Math.min(half, half * camera.aspect)) * (camera.aspect < 1 ? 0.8 : 1);
    controls.maxDistance = reach * 1.8;
    return new Vector3(0.35, 0.3, 1).normalize().multiplyScalar(reach * 1.02);
  }

  function fly(to, aim, offset) {
    controls.autoRotate = false;
    flight = {
      from: camera.position.clone(),
      aimFrom: controls.target.clone(),
      offsetFrom: aside.clone(),
      to,
      aim,
      offset,
      begun: performance.now(),
    };
  }

  function build(list) {
    const first = !tests.length;
    // The run goes on finding tests, which have no place before the next layout.
    tests = [...list];
    const plan = layout(tests);
    for (const thing of drawn) {
      scene.remove(thing);
      thing.geometry.dispose();
    }
    geometry = new BufferGeometry();
    const place = new Float32Array(tests.length * 3);
    tests.forEach((test, i) => test.at.toArray(place, i * 3));
    geometry.setAttribute("position", new BufferAttribute(place, 3));
    for (const name of ["aStart", "aEnd", "aState", "aIndex"]) {
      geometry.setAttribute(name, new BufferAttribute(new Float32Array(tests.length), 1));
    }
    geometry.setIndex([...tests.keys()]);
    const seeds = new Points(geometry, material);
    seeds.frustumCulled = false;
    const branches = new LineSegments(new BufferGeometry().setFromPoints(plan.lines), wood);
    drawn = [branches, seeds];
    scene.add(...drawn);
    radius = tests.reduce((most, test) => Math.max(most, test.at.length()), 1);
    labels = plan.labels.map(({ name, at }) => {
      const element = document.createElement("span");
      element.className = "label";
      element.textContent = name;
      return { element, at };
    });
    labelBox.replaceChildren(...labels.map(({ element }) => element));
    resize();
    const place0 = homePlace();
    if (first) {
      camera.position.copy(place0);
      controls.target.set(0, 0, 0);
    }
    refresh();
  }

  /** Takes over what has become known about the tests. */
  function refresh() {
    if (!geometry) return;
    const { aStart, aEnd, aState, aIndex } = geometry.attributes;
    tests.forEach((test, i) => {
      aStart.array[i] = test.start;
      aEnd.array[i] = test.end;
      aState.array[i] = test.state;
      aIndex.array[i] = i;
    });
    for (const column of [aStart, aEnd, aState, aIndex]) column.needsUpdate = true;
  }

  function onScreen(place) {
    point.copy(place).project(camera);
    return {
      x: ((point.x + 1) / 2) * size.width,
      y: ((1 - point.y) / 2) * size.height,
      ahead: point.z < 1,
    };
  }

  const depths = [];
  function sort() {
    const { array } = geometry.index;
    tests.forEach((test, i) => (depths[i] = test.at.distanceToSquared(camera.position)));
    array.sort((a, b) => depths[b] - depths[a]);
    geometry.index.needsUpdate = true;
  }

  /** Of two labels that overlap the nearer one stays, and none covers a failed test. */
  function placeLabels(marks) {
    const taken = marks.slice(0, 60).map((test) => {
      const { x, y } = onScreen(test.at);
      const away = test.at.distanceTo(camera.position);
      const ring = Math.max(14, RING * (uniforms.uScale.value / renderer.getPixelRatio() / away));
      return [x - ring, y - ring, x + ring, y + ring];
    });
    const near = [...labels].sort(
      (a, b) => a.at.distanceToSquared(camera.position) - b.at.distanceToSquared(camera.position),
    );
    for (const { element, at, width } of near) {
      const { x, y, ahead } = onScreen(at);
      const box = [x - width / 2 - 4, y, x + width / 2 + 4, y + 18];
      const free = taken.every(
        ([left, top, right, bottom]) =>
          box[2] < left || box[0] > right || box[3] < top || box[1] > bottom,
      );
      element.style.transform = `translate(${(x - width / 2).toFixed(1)}px,${y.toFixed(1)}px)`;
      element.style.opacity = ahead && free ? 1 : 0;
      if (ahead && free) taken.push(box);
    }
  }

  function draw(at, values, marks) {
    if (!geometry) return false;
    for (const [name, value] of Object.entries(values)) uniforms[name].value = value;
    if (flight) {
      const t = calm ? 1 : Math.min((at - flight.begun) / FLIGHT, 1);
      camera.position.lerpVectors(flight.from, flight.to, ease(t));
      controls.target.lerpVectors(flight.aimFrom, flight.aim, ease(t));
      aside.lerpVectors(flight.offsetFrom, flight.offset, ease(t));
      lay();
      if (t === 1) flight = undefined;
    }
    const moved = controls.update() || stale;
    stale = false;
    if (moved) sort();
    renderer.render(scene, camera);
    if (moved) placeLabels(marks);
    return moved || Boolean(flight) || controls.autoRotate;
  }

  controls.addEventListener("start", () => {
    controls.autoRotate = false;
    flight = undefined;
    onMove();
  });
  controls.addEventListener("change", onMove);

  return {
    build,
    refresh,
    draw,
    resize() {
      resize();
      onMove();
    },
    rest() {
      controls.autoRotate = false;
    },
    get radius() {
      return radius;
    },
    /** Goes close to a test and sets it in the middle of what `free` leaves of the canvas. */
    visit(test, free) {
      const out = test.at.clone().normalize();
      const offset = new Vector2(
        (size.width - free.width) / 2 - free.left,
        (size.height - free.height) / 2 - free.top,
      );
      fly(test.at.clone().addScaledVector(out, CLOSE_UP), test.at.clone(), offset);
    },
    /** Moves the picture just so far that a test lies inside `free`. */
    uncover(test, free) {
      const { x, y } = onScreen(test.at);
      const into = (value, from, length) =>
        Math.min(Math.max(value, from + 40), from + Math.max(length - 40, 40));
      const offset = new Vector2(
        aside.x + x - into(x, free.left, free.width),
        aside.y + y - into(y, free.top, free.height),
      );
      if (offset.distanceTo(aside) > 1) {
        fly(camera.position.clone(), controls.target.clone(), offset);
      }
    },
    home() {
      fly(homePlace(), new Vector3(), new Vector2());
    },
    centre() {
      if (aside.length() > 1) fly(camera.position.clone(), controls.target.clone(), new Vector2());
    },
    pick(x, y, reach) {
      let best;
      let near = reach;
      for (const test of tests) {
        const seen = onScreen(test.at);
        const away = Math.hypot(seen.x - x, seen.y - y);
        if (seen.ahead && away < near) [near, best] = [away, test];
      }
      return best;
    },
    turn(left, up) {
      controls.autoRotate = false;
      flight = undefined;
      const from = camera.position.clone().sub(controls.target);
      from.applyAxisAngle(camera.up, left);
      from.applyAxisAngle(new Vector3().crossVectors(camera.up, from).normalize(), up);
      camera.position.copy(controls.target).add(from);
      onMove();
    },
    zoom(share) {
      controls.autoRotate = false;
      flight = undefined;
      camera.position.lerp(controls.target, share);
      onMove();
    },
  };
}
