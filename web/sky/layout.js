import { Vector3 } from "three";

const TURN = Math.PI * (3 - Math.sqrt(5));
const SPACING = 1.15;

const onSphere = (index, count) => {
  const y = 1 - (2 * (index + 0.5)) / count;
  const ring = Math.sqrt(1 - y * y);
  return new Vector3(Math.cos(TURN * index) * ring, y, Math.sin(TURN * index) * ring);
};

const group = (items, key) => {
  const groups = new Map();
  for (const item of items) {
    const name = key(item);
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name).push(item);
  }
  return groups;
};

/** Pushes heads apart until none overlaps, while each is drawn to where its crate lies. */
function spread(heads) {
  const push = new Vector3();
  for (let round = 0; round < 260; round += 1) {
    for (const head of heads) head.at.lerp(head.home, 0.03);
    for (let i = 0; i < heads.length; i += 1) {
      for (let j = i + 1; j < heads.length; j += 1) {
        const [a, b] = [heads[i], heads[j]];
        push.subVectors(a.at, b.at);
        const gap = a.radius + b.radius + 3 - push.length();
        if (gap > 0) {
          push.setLength(gap / 2);
          a.at.add(push);
          b.at.sub(push);
        }
      }
    }
  }
}

/** Lays tests out as seed heads: a crate is a stem, a module a head, a test a seed. */
export function layout(tests) {
  const crates = [...group(tests, (test) => test.crate)].sort((a, b) => b[1].length - a[1].length);
  const heads = [];
  const stems = crates.map(([name, members], index) => {
    const direction = onSphere(index, crates.length);
    const own = [...group(members, (test) => test.module).values()].map((seeds, place, all) => {
      const lean = onSphere(place, all.length).multiplyScalar(all.length > 1 ? 0.55 : 0);
      const home = direction.clone().add(lean).normalize().multiplyScalar(30);
      const radius = SPACING * Math.sqrt(seeds.length) + 0.6;
      const head = { seeds, home, at: home.clone(), radius };
      heads.push(head);
      return head;
    });
    return { name, heads: own };
  });
  spread(heads);

  const lines = [];
  const curve = (from, to) => {
    const bend = from.clone().lerp(to, 0.5).add(to.clone().multiplyScalar(0.12));
    let last = from;
    for (let step = 1; step <= 10; step += 1) {
      const t = step / 10;
      const next = from
        .clone()
        .multiplyScalar((1 - t) ** 2)
        .addScaledVector(bend, 2 * t * (1 - t))
        .addScaledVector(to, t * t);
      lines.push(last, next);
      last = next;
    }
  };
  const labels = stems.map(({ name, heads: own }) => {
    const node = new Vector3();
    for (const head of own) node.add(head.at);
    node.divideScalar(own.length).multiplyScalar(0.55);
    curve(new Vector3(), node);
    for (const head of own) {
      curve(node, head.at);
      const out = head.at.clone().sub(node).normalize();
      const u = new Vector3(0, 1, 0).cross(out);
      if (u.lengthSq() < 0.01) u.set(1, 0, 0).cross(out);
      u.normalize();
      const v = out.clone().cross(u);
      head.seeds.forEach((test, k) => {
        const r = SPACING * Math.sqrt(k + 0.3);
        const sink = (r * r) / (2.6 * head.radius);
        test.at = head.at
          .clone()
          .addScaledVector(u, r * Math.cos(k * TURN))
          .addScaledVector(v, r * Math.sin(k * TURN))
          .addScaledVector(out, 0.35 * head.radius - sink);
      });
    }
    return { name, at: node };
  });
  return { lines, labels };
}
