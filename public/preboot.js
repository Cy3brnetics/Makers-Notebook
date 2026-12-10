// Apply the saved design before the first paint (src/lib/design.svelte.ts re-applies it),
// so a light design does not flash dark on reload.
(function () {
  var light = { bench: "#cdc9bf", paper: "#e9e2d2" };
  var bg = { classic: "#0a0a0c", studio: "#0e0f12", blueprint: "#0a1f3a", tty: "#000000" };
  try {
    var d = localStorage.getItem("mn.design");
    if (!d || !(d in light || d in bg)) return;
    var r = document.documentElement;
    r.dataset.design = d;
    r.style.colorScheme = d in light ? "light" : "dark";
    r.style.background = light[d] || bg[d];
  } catch (e) {}
})();
