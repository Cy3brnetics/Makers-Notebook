import { expect, it } from "vitest";
import * as T from "three";
import { caliperPoint } from "./caliper";

it("picks transformed triangle-soup vertices and perspective-correct edges with a CSS pixel tolerance", () => {
  const geometry = new T.BufferGeometry();
  geometry.setAttribute("position", new T.Float32BufferAttribute([0,0,0, 4,0,-4, 0,4,0], 3));
  const mesh = new T.Mesh(geometry);
  mesh.position.set(-1,-1,-6);
  mesh.rotation.z = 0.25;
  mesh.updateMatrixWorld();
  const camera = new T.PerspectiveCamera(50, 2, 0.1, 100);
  const pick = (x: number, y: number, width = 800) => {
    const local = new T.Vector3(x,y,-x);
    const point = mesh.localToWorld(local);
    const ndc = point.clone().project(camera);
    const ray = new T.Raycaster();
    ray.setFromCamera(new T.Vector2(ndc.x,ndc.y),camera);
    const hit = ray.intersectObject(mesh)[0];
    return mesh.worldToLocal(caliperPoint(hit,camera,width,width / 2));
  };
  expect(pick(0.02,0.02).length()).toBeLessThan(1e-9);
  const edge = pick(2,0.04);
  expect(Math.abs(edge.y)).toBeLessThan(1e-9);
  expect(edge.x).toBeCloseTo(2, 1);
  expect(pick(2,0.04,8000).y).toBeCloseTo(0.04);
  expect(pick(1,1).y).toBeCloseTo(1);
});
