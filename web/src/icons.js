const SVG_NS = "http://www.w3.org/2000/svg";

const ICON_PATHS = {
  // Original Dryrun geometric mark: two offset layered planes (shadow + real).
  mark: '<rect x="3" y="5" width="9" height="10" rx="1.5" stroke="currentColor" stroke-width="1.5"/><path d="M7 3h7.5A1.5 1.5 0 0 1 16 4.5V13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>',
  sun: '<circle cx="8" cy="8" r="3" stroke="currentColor" stroke-width="1.5"/><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>',
  moon: '<path d="M13.2 9.8A5.5 5.5 0 0 1 6.2 2.8a5.5 5.5 0 1 0 7 7Z" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>',
  plus: '<path d="M8 3v10M3 8h10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>',
  edit: '<path d="M11.3 2.7a1.5 1.5 0 0 1 2.1 2.1L5.8 12.4l-2.9.7.7-2.9 7.7-7.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>',
  trash: '<path d="M2.5 4.5h11M6 4.5V3h4v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>',
  arrowRight: '<path d="M3 8h10M9.5 4.5L13 8l-3.5 3.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>',
  shieldAlert: '<path d="M8 1.8L13.5 4v4c0 3.3-2.3 5.5-5.5 6.4C4.8 13.5 2.5 11.3 2.5 8V4L8 1.8Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8 5.4v3.2M8 11.1h.01" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>',
  key: '<circle cx="5.5" cy="8" r="2.7" stroke="currentColor" stroke-width="1.4"/><path d="M8.2 8H14v2.2M11.8 8v1.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>',
  fileText: '<path d="M4 2.2h5.2L12.8 5.8v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V3.2a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M9 2.4v3.6h3.6M5.4 8.5h5.2M5.4 11.2h3.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>',
  table: '<rect x="2.3" y="2.8" width="11.4" height="10.4" rx="1.2" stroke="currentColor" stroke-width="1.4"/><path d="M2.5 6.4h11M6.3 6.5v6.5" stroke="currentColor" stroke-width="1.3"/>',
  fileCode: '<path d="M4 2.2h5.2L12.8 5.8v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V3.2a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M6.4 8.4L4.9 9.9l1.5 1.5M9.6 8.4l1.5 1.5-1.5 1.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>',
  check: '<path d="M3.2 8.4l3.1 3.1 6.5-6.8" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>',
  x: '<path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>',
  search: '<circle cx="7.2" cy="7.2" r="4.3" stroke="currentColor" stroke-width="1.5"/><path d="M10.5 10.5L13.6 13.6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>',
  folder: '<path d="M2.2 4.2a1 1 0 0 1 1-1h3.1l1.3 1.4h5.2a1 1 0 0 1 1 1v6.2a1 1 0 0 1-1 1H3.2a1 1 0 0 1-1-1V4.2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>',
};

/**
 * Creates a decorative inline SVG icon element.
 * @param {keyof typeof ICON_PATHS} name
 * @param {number} [size=16]
 * @returns {SVGSVGElement}
 */
export function createIcon(name, size = 16) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("fill", "none");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("dr-icon");
  svg.innerHTML = ICON_PATHS[name] ?? ICON_PATHS.fileText;
  return svg;
}
