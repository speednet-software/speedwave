export type IconName = "check" | "x" | "hand" | "clock" | "warn" | "pause" | "play" | "stop" | "plus" | "dot" | "logo";

interface Shape {
  box: string;
  paint: "stroke" | "fill";
  paths: string[];
}

const SVG = "http://www.w3.org/2000/svg";

const SHAPES: Record<IconName, Shape> = {
  check: { box: "0 0 24 24", paint: "stroke", paths: ["m5 12 5 5 9-10"] },
  x: { box: "0 0 24 24", paint: "stroke", paths: ["M6 6l12 12M18 6 6 18"] },
  hand: {
    box: "0 0 24 24",
    paint: "stroke",
    paths: [
      "M8 13V5.5a1.5 1.5 0 0 1 3 0V11m0-6.5a1.5 1.5 0 0 1 3 0V11m0-5a1.5 1.5 0 0 1 3 0v6m0-3a1.5 1.5 0 0 1 3 0v5a7 7 0 0 1-7 7h-1a6 6 0 0 1-5-2.7L4.6 15a1.5 1.5 0 0 1 2.4-1.8L8 14.5",
    ],
  },
  clock: { box: "0 0 24 24", paint: "stroke", paths: ["M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0", "M12 7v5l3 2"] },
  warn: { box: "0 0 24 24", paint: "stroke", paths: ["M12 3 2 21h20L12 3Z", "M12 10v5M12 18v.5"] },
  pause: { box: "0 0 24 24", paint: "fill", paths: ["M6 5h4v14H6zM14 5h4v14h-4z"] },
  play: { box: "0 0 24 24", paint: "fill", paths: ["M7 5v14l12-7z"] },
  stop: { box: "0 0 24 24", paint: "stroke", paths: ["M8 6h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2Z"] },
  plus: { box: "0 0 24 24", paint: "stroke", paths: ["M12 5v14M5 12h14"] },
  dot: { box: "0 0 24 24", paint: "fill", paths: ["M8 12a4 4 0 1 0 8 0a4 4 0 1 0-8 0"] },
  logo: {
    box: "0 0 82 80",
    paint: "fill",
    paths: [
      "M82 27.4473L68.4717 52.2275L24.4268 80L0 66.2764V9.62598L33.1777 0L82 27.4473ZM31 51H39.5L50 38V47H53.5L61 33H57.1631L53.5 39.5L53.5811 33H48.5L39 45L45.5 33L43 29L31 51ZM10 41.5H27.5L26.2695 43.7061H8.85254L7 47H29.0293L33.8281 38.3525H16.7383L17.9121 36.2939H35L37 33H15L10 41.5Z",
    ],
  },
};

export function icon(name: IconName, className = "icon-svg"): SVGSVGElement {
  const shape = SHAPES[name];
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", shape.box);
  svg.setAttribute("class", className);
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", shape.paint === "fill" ? "currentColor" : "none");
  if (shape.paint === "stroke") {
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "2");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
  }
  for (const d of shape.paths) {
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", d);
    if (name === "logo") {
      path.setAttribute("fill-rule", "evenodd");
      path.setAttribute("clip-rule", "evenodd");
    }
    svg.append(path);
  }
  return svg;
}
