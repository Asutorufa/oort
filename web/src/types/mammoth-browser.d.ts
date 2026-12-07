/** Mammoth's standalone browser build: the same API as the package's main entry. */
declare module "mammoth/mammoth.browser.min.js" {
  const mammoth: typeof import("mammoth");
  export default mammoth;
}
