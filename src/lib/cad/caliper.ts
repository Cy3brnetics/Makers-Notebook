import * as THREE from "three";

/** Pick on the intersected triangle in CSS pixels. Keep all returned points in world space. */
export function caliperPoint(hit: THREE.Intersection, camera: THREE.Camera, width: number, height: number, planes: THREE.Plane[] = []) {
  const mesh = hit.object as THREE.Mesh;
  if (!hit.face || !mesh.isMesh) return hit.point.clone();
  const positions = mesh.geometry.getAttribute("position");
  const vertices = [hit.face.a, hit.face.b, hit.face.c].map(i =>
    new THREE.Vector3().fromBufferAttribute(positions, i).applyMatrix4(mesh.matrixWorld));
  const project = (p: THREE.Vector3) => {
    const clip = new THREE.Vector4(p.x, p.y, p.z, 1).applyMatrix4(camera.matrixWorldInverse).applyMatrix4(camera.projectionMatrix);
    return { xy: new THREE.Vector2(clip.x * width, clip.y * height).multiplyScalar(0.5 / clip.w), w: clip.w, z: clip.z / clip.w };
  };
  const cursor = project(hit.point).xy;
  const screen = vertices.map(project);
  const visible = (p: THREE.Vector3) => planes.every(plane => plane.distanceToPoint(p) >= 0);
  let nearest = 8 ** 2;
  let result: THREE.Vector3 | undefined;
  for (const [i, p] of vertices.entries()) {
    const s = screen[i];
    const distance = cursor.distanceToSquared(s.xy);
    if (s.w > 0 && Math.abs(s.z) <= 1 && visible(p) && distance <= nearest) {
      nearest = distance;
      result = p;
    }
  }
  if (result) return result;
  for (let i = 0; i < 3; i++) {
    const j = (i + 1) % 3;
    const a = screen[i], b = screen[j];
    const direction = b.xy.clone().sub(a.xy);
    if (a.w <= 0 || b.w <= 0 || !direction.lengthSq()) continue;
    const t = THREE.MathUtils.clamp(cursor.clone().sub(a.xy).dot(direction) / direction.lengthSq(), 0, 1);
    const distance = a.xy.clone().addScaledVector(direction, t).distanceToSquared(cursor);
    if (distance > nearest || Math.abs(a.z + t * (b.z - a.z)) > 1) continue;
    // Undo perspective foreshortening before interpolating the world coordinates.
    const p = vertices[i].clone().lerp(vertices[j], t * a.w / ((1 - t) * b.w + t * a.w));
    if (visible(p)) {
      nearest = distance;
      result = p;
    }
  }
  return result ?? hit.point.clone();
}
