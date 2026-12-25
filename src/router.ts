export type Page = "record" | "stream" | "audio" | "recordings" | "settings";
export type Route = { page: Page; param?: string };

const PAGES: Page[] = ["record", "stream", "audio", "recordings", "settings"];

export function parseHash(hash: string): Route {
  const page = hash.replace(/^#\/?/, "") as Page;
  return { page: PAGES.includes(page) ? page : "record" };
}

export function navigate(r: Route): void {
  window.location.hash = `#/${r.page}`;
}

export function startRouter(show: (r: Route) => void): void {
  const go = () => show(parseHash(window.location.hash));
  window.addEventListener("hashchange", go);
  go();
}
