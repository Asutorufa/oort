/** Whether an SVG has colors of its own (or a picture inside), which painting it in one color would lose. */
export function isColored(svg: string): boolean {
  if (svg.includes("currentColor")) return false;
  const colors = svg.match(/#[0-9a-f]{3,8}\b|rgba?\([^)]*\)/gi) ?? [];
  return svg.includes("data:image") || colors.some((c) => !/^#(000|fff|000000|ffffff)$/i.test(c));
}
