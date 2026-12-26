// The 3D mixing desk behind the first five screens of the page. It is AudTato's logo built as an
// object: seven channels, cut in two. The light half is what you hear, the dark half what the stream hears.
import {
  AmbientLight, BoxGeometry, CanvasTexture, Color, CylinderGeometry, DirectionalLight, ExtrudeGeometry, Group,
  InstancedMesh, MathUtils, Matrix4, Mesh, MeshBasicMaterial, MeshStandardMaterial, NeutralToneMapping,
  PerspectiveCamera, Plane, PlaneGeometry, PMREMGenerator, Raycaster, Scene, ShadowMaterial, Shape, SRGBColorSpace,
  TextureLoader, Vector2, Vector3, WebGLRenderer,
} from "./assets/three-0.188.0.min.js";

const { damp, lerp, clamp, smoothstep } = MathUtils;
const phone = matchMedia("(max-width: 860px)");

/** Channels, with how loud each one starts in your mix and on the stream. */
const CHANNELS = [["Alerts", 0.3, 0.34], ["Browser", 0.52, 0.18], ["Music", 0.8, 0.62], ["Game", 1, 0.66], ["Chat", 0.7, 0.48], ["System", 0.38, 0], ["Mic", 0, 1]];
/** The soundboard's own six pads: color and the note it plays. */
const PADS = [["#5cc4f5", 659], ["#81c784", 784], ["#ff7043", 233], ["#ffd54f", 988], ["#ba68c8", 523], ["#90a4ae", 330]];

/**
 * One stop per screen of the page: where the camera is, what it looks at, how far to move the picture
 * [right, down] and how much width it shows, on a wide and on a tall window.
 */
const STOPS = [
  { from: [-3.4, 9.8, 15], at: [0, 1.3, 0], wide: [0.05, 0.1], tall: [0, 0.12], width: 25, narrow: 13.6, paper: "#0a84ff" },
  { from: [-4.6, 5.2, 7.4], at: [-1.9, 0.6, 0], wide: [0.245, 0.02], tall: [0, -0.13], width: 13.8, narrow: 7.4, paper: "#f2f5fa" },
  { from: [1.4, 6.6, 7], at: [4.2, 0.6, 0], wide: [-0.2, 0], tall: [0, -0.14], width: 9.6, narrow: 5.4, paper: "#ffb02e" },
  { from: [5, 8.4, 13], at: [0, 1.4, 0], wide: [0.2, 0.01], tall: [0, -0.13], width: 23, narrow: 13.6, paper: null },
  { from: [0, 2.4, 12], at: [0, 2.4, 0], wide: [0, 0.13], tall: [0, 0.02], width: 14.5, narrow: 8.4, paper: "#101319" },
];

export async function openShowroom(show, canvas, themes) {
  // Slow software graphics would make scrolling stutter, so those visitors keep the pictures.
  const renderer = new WebGLRenderer({ canvas, antialias: true, alpha: true, failIfMajorPerformanceCaveat: !window.allowSoftware });
  canvas.addEventListener("webglcontextlost", () => {
    show.classList.remove("live");
    for (const text of words) text.style.opacity = "";
  });
  await document.fonts.load("600 58px Gabarito"); // for the names on the desk
  renderer.toneMapping = NeutralToneMapping;
  renderer.shadowMap.enabled = true;

  const scene = new Scene();
  const camera = new PerspectiveCamera(30, 1, 0.1, 80);
  scene.environment = studio(renderer);
  scene.environmentIntensity = 0.75;
  const sun = new DirectionalLight("#fff", 2.4);
  sun.position.set(-5, 10, 3);
  sun.castShadow = true;
  sun.shadow.mapSize.setScalar(phone.matches ? 1024 : 2048);
  sun.shadow.radius = 5;
  sun.shadow.normalBias = 0.02;
  Object.assign(sun.shadow.camera, { left: -9, right: 9, top: 8, bottom: -8, near: 1, far: 26 });
  scene.add(sun, new AmbientLight("#fff", 0.25));

  // Materials. The ones a theme recolors are kept by name.
  const mat = (color, roughness = 0.5, more) => new MeshStandardMaterial({ color, roughness, ...more });
  const skin = {
    base: mat("#101115", 0.6), you: mat("#f5f6f8", 0.42), them: mat("#1c1e26", 0.5), accent: mat("#0a84ff", 0.35),
    glass: mat("#0a0b0e", 0.12),
  };
  const slot = mat("#050608", 0.9);
  const add = (parent, geometry, material, x = 0, y = 0, z = 0) => {
    const mesh = new Mesh(geometry, material);
    mesh.position.set(x, y, z);
    mesh.castShadow = mesh.receiveShadow = true;
    parent.add(mesh);
    return mesh;
  };

  // The desk. Its surface is y = 0.
  const world = new Group();
  const desk = new Group();
  desk.rotation.x = 0.13;
  desk.position.y = 0.95;
  world.add(desk);
  scene.add(world);
  add(desk, slab(11.6, 6.9, 0.7, 0.55, 0.1), skin.base, 0, -0.78, 0);
  add(desk, slab(8.3, 2.98, 0.12, 0.3, 0.04), skin.you, -1.4, -0.12, -1.72);
  add(desk, slab(8.3, 2.98, 0.12, 0.3, 0.04), skin.them, -1.4, -0.12, 1.72);
  add(desk, slab(2.45, 6.42, 0.12, 0.3, 0.04), skin.base, 4.2, -0.12, 0);

  // Channels: a lit name on the cut, and above and below it a fader and a level meter.
  const X = (n) => -4.85 + n * 1.15;
  const names = add(desk, new PlaneGeometry(8.1, 0.4), new MeshBasicMaterial({ map: labels(), toneMapped: false }), -1.4, 0.012, 0);
  names.rotation.x = -Math.PI / 2;
  add(desk, slab(8.3, 0.42, 0.1, 0.1, 0.03), skin.glass, -1.4, -0.095, 0);
  const LEDS = 14;
  const lamps = new InstancedMesh(new BoxGeometry(0.13, 0.03, 0.11), new MeshBasicMaterial({ toneMapped: false }), CHANNELS.length * 2 * LEDS);
  desk.add(lamps);
  const REACH = [0.72, 2.82]; // how far a fader is from the cut at silent and at full
  const cap = slab(0.62, 0.36, 0.3, 0.08, 0.05), slit = new BoxGeometry(0.07, 0.02, 2.4), mark = new BoxGeometry(0.5, 0.02, 0.045);
  const faders = [];
  CHANNELS.forEach(([name, you, them], n) => [you, them].forEach((value, side) => {
    const away = side ? 1 : -1;
    add(desk, slit, slot, X(n), 0.002, away * 1.77);
    const material = name === "Mic" ? skin.accent : side ? skin.you : skin.them;
    const knob = add(desk, cap, material, X(n), 0.05, 0);
    add(knob, mark, name === "Mic" ? skin.you : side ? skin.them : skin.you, 0, 0.3, 0);
    for (let i = 0; i < LEDS; i++) {
      lamps.setMatrixAt(faders.length * LEDS + i, new Matrix4().makeTranslation(X(n) + 0.47, 0.01, away * (0.62 + i * 0.17)));
    }
    faders.push({ knob, away, value, shown: value, level: 0, n, side });
  }));

  // Six sound pads
  const pads = PADS.map(([color, note], n) => {
    const material = new MeshStandardMaterial({ color, roughness: 0.55, emissive: color, emissiveIntensity: 0.12 });
    const pad = add(desk, slab(0.98, 0.98, 0.26, 0.2, 0.07), material, 3.65 + (n % 2) * 1.1, 0, -1.55 + Math.floor(n / 2) * 1.55);
    return Object.assign(pad, { note, glow: 0 });
  });

  // The screen shows real pictures of the app. It stands behind the desk until the last stop.
  const screen = new Group();
  add(screen, slab(7.5, 4.86, 0.22, 0.24, 0.05), skin.base, 0, 0, 0).rotation.x = Math.PI / 2;
  const face = add(screen, new PlaneGeometry(7.2, 4.6), new MeshBasicMaterial({ toneMapped: false }), 0, 0, 0.23);
  face.castShadow = false;
  const hinge = add(world, new CylinderGeometry(0.16, 0.16, 5, 24).rotateZ(Math.PI / 2), skin.base, 0, 1.4, -3.55);
  scene.add(screen);
  const pictures = new Map();
  const load = (file, shown) => {
    if (!pictures.has(file)) {
      const texture = new TextureLoader().load(file, shown);
      texture.colorSpace = SRGBColorSpace;
      texture.anisotropy = renderer.capabilities.getMaxAnisotropy();
      pictures.set(file, texture);
    }
    return pictures.get(file);
  };

  // What it stands on: a shadow from the light, and a soft dark patch where it touches.
  const floor = add(world, new PlaneGeometry(60, 60).rotateX(-Math.PI / 2), new ShadowMaterial({ opacity: 0.22 }));
  floor.castShadow = false;
  const patch = add(world, new PlaneGeometry(16, 11).rotateX(-Math.PI / 2), new MeshBasicMaterial({ map: softPatch(), transparent: true, depthWrite: false }), 0, 0.01, 0);
  patch.castShadow = patch.receiveShadow = false;

  // Themes
  let theme = themes[0];
  const goal = Object.fromEntries(Object.keys(skin).map((name) => [name, skin[name].color.clone()]));
  const lamp = { on: new Color(), high: new Color(), off: new Color() };
  function wear(next) {
    theme = next;
    goal.base.set(theme.canvas);
    goal.them.set(theme.card);
    goal.you.set(theme.ink);
    goal.accent.set(theme.accent);
    lamp.on.set(theme.mint);
    lamp.high.set(theme.amber);
    lamp.off.set(theme.elevated);
    drawn = false;
  }

  // Scrolling moves along the stops. Each one holds for a while around its own screen.
  const parts = [...show.querySelectorAll("section")];
  const words = parts.map((part) => part.querySelector(":scope > div"));
  function place() {
    const middle = scrollY + innerHeight / 2;
    const centers = parts.map((part) => part.offsetTop + show.offsetTop + part.offsetHeight / 2);
    let n = centers.findLastIndex((center) => center <= middle);
    if (n < 0) return 0;
    if (n === parts.length - 1) return n;
    return n + smoothstep((middle - centers[n]) / (centers[n + 1] - centers[n]), 0.22, 0.78);
  }

  const view = { at: place(), lean: new Vector2(), leanTo: new Vector2() };
  const paper = new Color(), mixed = new Color(), spot = new Vector3(), from = new Vector3(), look = new Vector3();
  const screenHome = { y: 2.75, z: -3.6, tilt: -0.24, size: 0.74 };
  let drawn = false, last = 0, size = "";

  function frame(now) {
    const dt = Math.min((now - last) / 1000, 0.1);
    last = now;
    const box = canvas.getBoundingClientRect();
    if (box.bottom < 0 || document.hidden) return;

    const wanted = `${canvas.clientWidth}x${canvas.clientHeight}x${devicePixelRatio}`;
    if (wanted !== size) {
      size = wanted;
      renderer.setPixelRatio(Math.min(devicePixelRatio, phone.matches ? 1.5 : 2));
      renderer.setSize(canvas.clientWidth, canvas.clientHeight, false);
    }
    view.at = drawn ? damp(view.at, place(), 9, dt) : place();
    drawn = true;
    const n = Math.min(Math.floor(view.at), STOPS.length - 2), k = view.at - n;
    const a = STOPS[n], b = STOPS[n + 1];
    const alone = smoothstep(view.at, 3.05, 3.95); // the desk is gone, only the window is left

    // Camera
    const aspect = canvas.clientWidth / canvas.clientHeight;
    const shift = aspect < 1 ? "tall" : "wide";
    // A very wide, low window must still show the height that a 16:10 one does, and a tablet the height of a phone.
    const across = (stop) => (aspect < 1 ? stop.narrow * Math.max(1, aspect / 0.55) : stop.width * Math.max(1, aspect / 1.6));
    const stand = (stop, to) => {
      spot.fromArray(stop.at);
      to.fromArray(stop.from).sub(spot).setLength(across(stop) / (2 * Math.tan(MathUtils.degToRad(15)) * aspect)).add(spot);
      return spot;
    };
    look.copy(stand(a, camera.position)).lerp(stand(b, from), k);
    camera.position.lerp(from, k);
    view.lean.x = damp(view.lean.x, view.leanTo.x, 5, dt);
    view.lean.y = damp(view.lean.y, view.leanTo.y, 5, dt);
    camera.position.x += view.lean.x * 0.9;
    camera.position.y -= view.lean.y * 0.5;
    camera.lookAt(look);
    camera.aspect = aspect;
    const [w, h] = [canvas.clientWidth, canvas.clientHeight];
    camera.setViewOffset(w, h, -lerp(a[shift][0], b[shift][0], k) * w, -lerp(a[shift][1], b[shift][1], k) * h, w, h);

    // Words fade out before they pass over the desk
    words.forEach((text, n) => {
      const part = parts[n].getBoundingClientRect();
      const away = Math.abs(part.top + part.height / 2 - innerHeight / 2) / innerHeight;
      text.style.opacity = 1 - smoothstep(away, 0.15, 0.42);
    });

    // Paper behind it
    paper.set(a.paper ?? theme.accent).lerp(mixed.set(b.paper ?? theme.accent), k);
    show.style.backgroundColor = `#${paper.getHexString()}`;

    // The desk drops away and its screen comes to the front
    world.position.y = -9 * alone * alone;
    world.rotation.x = alone * 0.5;
    world.visible = alone < 0.98;
    screen.position.set(0, lerp(screenHome.y, 2.4, alone), lerp(screenHome.z, 0, alone));
    screen.rotation.x = lerp(screenHome.tilt, 0, alone);
    screen.scale.setScalar(lerp(screenHome.size, 1, alone));
    floor.material.opacity = 0.22 * (1 - alone);
    patch.material.opacity = 0.55 * (1 - alone);
    hinge.visible = alone < 0.02;
    const picture = load(view.at > 1.5 && view.at < 2.5 ? "./assets/app-pads.webp" : theme.picture);
    if (face.material.map !== picture && picture.image) {
      face.material.map = picture;
      face.material.needsUpdate = true;
    }

    // Colors, faders, meters, pads
    for (const name in skin) skin[name].color.lerp(goal[name], 1 - Math.exp(-7 * dt));
    const quiet = smoothstep(view.at, 0.35, 0.95); // the Music fader is pulled down on the stream side
    faders.forEach((fader, f) => {
      const target = f === 5 && !fader.touched ? fader.value * (1 - quiet) : fader.value;
      fader.shown = damp(fader.shown, target, fader === held ? 40 : 10, dt);
      fader.knob.position.z = fader.away * lerp(...REACH, fader.shown);
      const beat = 0.55 + 0.45 * Math.abs(Math.sin(now / (190 + fader.n * 23) + fader.n * 2) * Math.sin(now / 610 + fader.n));
      const loud = fader.shown * beat;
      fader.level = loud > fader.level ? damp(fader.level, loud, 22, dt) : damp(fader.level, loud, 5, dt);
      for (let i = 0; i < LEDS; i++) {
        lamps.setColorAt(f * LEDS + i, i / LEDS >= fader.level - 0.01 ? lamp.off : i > LEDS - 4 ? lamp.high : lamp.on);
      }
    });
    lamps.instanceColor.needsUpdate = true;
    const turn = Math.floor(now / 420) % 9;
    const showing = clamp(1 - Math.abs(view.at - 2) * 1.6, 0, 1);
    pads.forEach((pad, p) => {
      if (showing && !played && [0, 3, 4, 1, 5, 2][turn] === p) pad.glow = Math.max(pad.glow, 0.8 * showing);
      pad.glow = damp(pad.glow, 0, 5, dt);
      pad.material.emissiveIntensity = 0.12 + pad.glow * 0.9;
      pad.position.y = -0.12 * pad.glow;
    });
    renderer.render(scene, camera);
  }

  // Hands on it: drag a fader, press a pad
  const ray = new Raycaster(), point = new Vector2(), surface = new Plane(), hit = new Vector3();
  let held, played = false, audio;
  const aim = (event) => {
    const box = canvas.getBoundingClientRect();
    point.set((event.clientX - box.left) / box.width * 2 - 1, 1 - (event.clientY - box.top) / box.height * 2);
    ray.setFromCamera(point, camera);
  };
  const under = (event) => {
    aim(event);
    const found = view.at < 3.4 && ray.intersectObjects([...pads, ...faders.map((fader) => fader.knob)], false)[0]?.object;
    if (!found) return {};
    const fader = event.pointerType !== "touch" && faders.find(({ knob }) => knob === found);
    return { fader, pad: pads.includes(found) && found };
  };
  function drag() {
    surface.setFromNormalAndCoplanarPoint(hit.set(0, 1, 0).applyQuaternion(desk.quaternion), spot.set(0, 0.35, 0).applyMatrix4(desk.matrixWorld));
    if (ray.ray.intersectPlane(surface, hit)) {
      held.value = clamp((desk.worldToLocal(hit).z * held.away - REACH[0]) / (REACH[1] - REACH[0]), 0, 1);
    }
  }
  function play(pad) {
    played = true;
    pad.glow = 1;
    audio ??= new AudioContext();
    const tone = audio.createOscillator(), volume = audio.createGain();
    tone.type = "triangle";
    tone.frequency.value = pad.note;
    volume.gain.setValueAtTime(0.0001, audio.currentTime);
    volume.gain.exponentialRampToValueAtTime(0.2, audio.currentTime + 0.01);
    volume.gain.exponentialRampToValueAtTime(0.0001, audio.currentTime + 0.7);
    tone.connect(volume).connect(audio.destination);
    tone.start();
    tone.stop(audio.currentTime + 0.75);
  }
  canvas.addEventListener("pointerdown", (event) => {
    const { fader, pad } = under(event);
    if (pad) play(pad);
    if (!fader) return;
    held = fader;
    held.value = held.shown;
    held.touched = true;
    canvas.setPointerCapture(event.pointerId);
    canvas.style.cursor = "grabbing";
  });
  addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    view.leanTo.set(event.clientX / innerWidth * 2 - 1, event.clientY / innerHeight * 2 - 1);
    if (held) {
      aim(event);
      drag();
    } else if (event.target === canvas) {
      const { fader, pad } = under(event);
      canvas.style.cursor = fader ? "grab" : pad ? "pointer" : "";
    }
  });
  const drop = () => { held = undefined; canvas.style.cursor = ""; };
  canvas.addEventListener("pointerup", drop);
  canvas.addEventListener("pointercancel", drop);

  wear(theme);
  for (const name in skin) skin[name].color.copy(goal[name]);
  await new Promise((shown) => load(theme.picture, shown));
  renderer.setAnimationLoop(frame);
  return { wear, get at() { return view.at; } };
}

/** A rounded plate lying flat, its underside at y = 0. */
function slab(width, depth, height, radius, bevel) {
  const [x, y, r] = [width / 2 - bevel, depth / 2 - bevel, Math.max(radius - bevel, 0.01)];
  const outline = new Shape()
    .moveTo(-x + r, -y).lineTo(x - r, -y).absarc(x - r, -y + r, r, -Math.PI / 2, 0)
    .lineTo(x, y - r).absarc(x - r, y - r, r, 0, Math.PI / 2)
    .lineTo(-x + r, y).absarc(-x + r, y - r, r, Math.PI / 2, Math.PI)
    .lineTo(-x, -y + r).absarc(-x + r, -y + r, r, Math.PI, Math.PI * 1.5);
  return new ExtrudeGeometry(outline, { depth: height - bevel * 2, bevelSize: bevel, bevelThickness: bevel, bevelSegments: 4, curveSegments: 10 })
    .rotateX(-Math.PI / 2).translate(0, bevel, 0);
}

function draw(width, height, paint) {
  const sheet = Object.assign(document.createElement("canvas"), { width, height });
  paint(sheet.getContext("2d"));
  const texture = new CanvasTexture(sheet);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 8;
  return texture;
}

const labels = () => draw(2048, 101, (pen) => {
  pen.fillStyle = "#0a0b0e";
  pen.fillRect(0, 0, 2048, 101);
  pen.fillStyle = "#f2f5fa";
  pen.font = "600 58px Gabarito, sans-serif";
  pen.textAlign = "center";
  pen.textBaseline = "middle";
  CHANNELS.forEach(([name], n) => pen.fillText(name, (n * 1.15 + 0.6) / 8.1 * 2048, 54));
});

const softPatch = () => draw(256, 176, (pen) => {
  pen.filter = "blur(18px)";
  pen.fillRect(44, 36, 168, 104);
});

/** Light for the reflections: a dim room with three softboxes. */
function studio(renderer) {
  const room = new Scene();
  room.background = new Color("#3a3f4a");
  const box = (power, width, height, x, y, z) => {
    const light = new Mesh(new PlaneGeometry(width, height), new MeshBasicMaterial({ color: new Color().setScalar(power) }));
    light.position.set(x, y, z);
    light.lookAt(0, 0, 0);
    room.add(light);
  };
  box(9, 7, 4, 0, 8, -3);
  box(5, 3, 8, -9, 4, 2);
  box(3, 2, 7, 9, 3, 3);
  const maker = new PMREMGenerator(renderer);
  const { texture } = maker.fromScene(room, 0.03);
  maker.dispose();
  return texture;
}
