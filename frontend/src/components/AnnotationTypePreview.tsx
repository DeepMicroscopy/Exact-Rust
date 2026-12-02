import type { ReactNode } from "react";

/** Shapes of annotation types, as the numbers of `vector_type`. */
export const SHAPE_IDS = [1, 2, 3, 4, 5, 6, 7, 8] as const;

export interface PreviewOptions {
  color: string;
  closed: boolean;
  clickable: boolean;
  multiFrame: boolean;
  nodes: number;
  width: number;
  height: number;
  unit: string;
}

const W = 120;
const H = 80;
const UNIT: Record<string, string> = { px: "px", mm: "mm", um: "µm" };

/** The corner points of a wobbly ring: a polygon of `n` points. */
export function ring(n: number, cx = 60, cy = 40, rx = 40, ry = 26): [number, number][] {
  return Array.from({ length: n }, (_, i) => {
    const a = (i / n) * Math.PI * 2 - Math.PI / 2;
    const wobble = 1 + 0.22 * Math.sin(i * 2.3 + 0.7);
    return [cx + Math.cos(a) * rx * wobble, cy + Math.sin(a) * ry * wobble] as [number, number];
  });
}
/** The points of a zig-zag line of `n` points. */
export function zigzag(n: number): [number, number][] {
  return Array.from({ length: n }, (_, i) => [14 + (i * 92) / Math.max(1, n - 1), i % 2 ? 24 : 56] as [number, number]);
}
const pts = (p: [number, number][]) => p.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
/** How many points the picture of a polygon or multi line has: the required number, else five. */
export const pointsOf = (nodes: number, min: number) => Math.min(9, Math.max(min, nodes > 0 ? nodes : 5));

function Handle({ x, y }: { x: number; y: number }) {
  return <rect x={x - 2.5} y={y - 2.5} width={5} height={5} fill="#fff" stroke="#222" strokeWidth={0.8} />;
}
function Dot({ x, y, c }: { x: number; y: number; c: string }) {
  return <circle cx={x} cy={y} r={2.6} fill={c} stroke="#fff" strokeWidth={0.9} />;
}
export function Cursor({ x, y }: { x: number; y: number }) {
  return <path transform={`translate(${x} ${y}) scale(0.9)`} d="M0 0 L0 15 L4 11.5 L7 18 L9.8 16.8 L6.8 10.5 L11.5 10.2 Z" fill="#fff" stroke="#111" strokeWidth={1} />;
}

/** The symbol of a shape in a 120 × 80 box: what the annotation looks like, and where its points are. */
export function ShapeArt({ shape, o, selected = false }: { shape: number; o: PreviewOptions; selected?: boolean }): ReactNode {
  const c = o.color;
  const sw = selected ? 2.6 : 1.8;
  const fill = `${c}33`;
  switch (shape) {
    case 1:
      return (
        <g>
          <rect x={22} y={16} width={76} height={48} fill={fill} stroke={c} strokeWidth={sw} />
          {selected && [[22, 16], [98, 16], [22, 64], [98, 64], [60, 16], [60, 64], [22, 40], [98, 40]].map(([x, y]) => <Handle key={`${x}-${y}`} x={x} y={y} />)}
        </g>
      );
    case 2:
      return (
        <g>
          <circle cx={60} cy={40} r={18} fill="none" stroke={c} strokeWidth={1} strokeDasharray="3 3" opacity={0.7} />
          <circle cx={60} cy={40} r={4.5} fill={c} stroke="#fff" strokeWidth={1.2} />
        </g>
      );
    case 3:
      return (
        <g>
          <line x1={22} y1={58} x2={98} y2={22} stroke={c} strokeWidth={sw} />
          <Dot x={22} y={58} c={c} />
          <Dot x={98} y={22} c={c} />
        </g>
      );
    case 4: {
      const p = zigzag(pointsOf(o.nodes, 2));
      return (
        <g>
          {o.closed ? <polygon points={pts(p)} fill="none" stroke={c} strokeWidth={sw} strokeLinejoin="round" /> : <polyline points={pts(p)} fill="none" stroke={c} strokeWidth={sw} strokeLinejoin="round" />}
          {p.map(([x, y], i) => <Dot key={i} x={x} y={y} c={c} />)}
        </g>
      );
    }
    case 5: {
      const p = ring(pointsOf(o.nodes, 3));
      return (
        <g>
          {o.closed ? <polygon points={pts(p)} fill={fill} stroke={c} strokeWidth={sw} strokeLinejoin="round" /> : <polyline points={pts(p)} fill="none" stroke={c} strokeWidth={sw} strokeLinejoin="round" />}
          {p.map(([x, y], i) => <Dot key={i} x={x} y={y} c={c} />)}
        </g>
      );
    }
    case 6: {
      const ratio = o.width > 0 && o.height > 0 ? o.width / o.height : 1;
      const h = Math.min(46, 46 / Math.max(1, ratio));
      const w = h * ratio;
      return (
        <g>
          <rect x={60 - w / 2} y={36 - h / 2} width={w} height={h} fill={fill} stroke={c} strokeWidth={sw} />
          <text x={60} y={H - 4} textAnchor="middle" fontSize={8.5} fill="currentColor">{`${o.width} × ${o.height} ${UNIT[o.unit] ?? o.unit}`}</text>
        </g>
      );
    }
    case 7:
      return (
        <g>
          <rect x={10} y={8} width={100} height={64} fill="none" stroke="currentColor" strokeWidth={1} opacity={0.5} />
          <rect x={14} y={12} width={92} height={56} fill={fill} stroke={c} strokeWidth={sw} strokeDasharray="5 3" />
          <text x={60} y={44} textAnchor="middle" fontSize={9} fill="currentColor">whole image</text>
        </g>
      );
    default: {
      // a mask: pixels of a blob
      const cells: ReactNode[] = [];
      for (let y = 0; y < 8; y++)
        for (let x = 0; x < 12; x++) {
          const d = ((x - 5.5) / 5) ** 2 + ((y - 3.6) / 3.2) ** 2 + 0.25 * Math.sin(x * 1.7 + y);
          if (d < 1) cells.push(<rect key={`${x}-${y}`} x={16 + x * 7.2} y={10 + y * 7.2} width={7.2} height={7.2} fill={c} opacity={0.75} />);
        }
      return <g>{cells}</g>;
    }
  }
}

function Svg({ children, w = W, h = H, label, className }: { children: ReactNode; w?: number; h?: number; label: string; className?: string }) {
  return (
    <svg viewBox={`0 0 ${w} ${h}`} role="img" aria-label={label} className={className}>
      {children}
    </svg>
  );
}

/** A tile for every shape, the current one marked: the shapes side by side. */
export function ShapeGallery({ shape, labels, o, onPick }: { shape: number; labels: Record<number, string>; o: PreviewOptions; onPick(id: number): void }) {
  return (
    <div className="shape-gallery" role="radiogroup" aria-label="Shapes" data-testid="shape-gallery">
      {SHAPE_IDS.map((id) => (
        <button type="button" key={id} role="radio" aria-checked={shape === id} className={`shape-tile ${shape === id ? "on" : ""}`} onClick={() => onPick(id)} data-testid={`shape-tile-${id}`} title={labels[id]}>
          <Svg label={labels[id]}>
            <ShapeArt shape={id} o={o} />
          </Svg>
          <span>{labels[id]}</span>
        </button>
      ))}
    </div>
  );
}

/** What the options of the type do, drawn: the shape, a click on it, and the frames of a stack. */
export function TypePreview({ shape, o, area, frames }: { shape: number; o: PreviewOptions; area: boolean; frames: boolean }) {
  const inside = shape === 6 ? [64, 30] : shape === 5 ? [58, 38] : [50, 36];
  return (
    <div className="type-preview" data-testid="type-preview">
      <figure data-testid="preview-shape">
        <Svg label="The shape">
          <ShapeArt shape={shape} o={o} />
        </Svg>
        <figcaption className="muted small">The shape and its points</figcaption>
      </figure>
      {area && (
        <figure data-testid="preview-click" data-clickable={o.clickable}>
          <Svg label={o.clickable ? "A click inside selects the annotation" : "Only a click on the outline selects the annotation"}>
            <ShapeArt shape={shape} o={o} selected={o.clickable} />
            <Cursor x={inside[0]} y={inside[1]} />
            {!o.clickable && (
              <g>
                <circle cx={inside[0] + 20} cy={inside[1] + 4} r={7} fill="#c33" />
                <path d={`M${inside[0] + 16.5} ${inside[1] + 0.5} l7 7 M${inside[0] + 23.5} ${inside[1] + 0.5} l-7 7`} stroke="#fff" strokeWidth={1.8} />
              </g>
            )}
          </Svg>
          <figcaption className="muted small">{o.clickable ? "A click inside selects it" : "Only a click on its outline selects it"}</figcaption>
        </figure>
      )}
      {frames && (
        <figure data-testid="preview-frames" data-multi={o.multiFrame}>
          <Svg w={3 * 46 + 8} h={H} label={o.multiFrame ? "The annotation is also shown in the previous and the next frame" : "The annotation is not shown in the previous and the next frame"}>
            {[0, 1, 2].map((i) => (
              <g key={i} transform={`translate(${i * 46} 0)`}>
                <rect x={2} y={6} width={42} height={52} rx={2} fill="none" stroke="currentColor" strokeWidth={i === 1 ? 2.4 : 0.9} opacity={i === 1 ? 1 : 0.6} />
                {(o.multiFrame || i === 1) && (
                  <g transform="translate(5 14) scale(0.3)">
                    <ShapeArt shape={shape} o={o} />
                  </g>
                )}
                <text x={23} y={72} textAnchor="middle" fontSize={8} fontWeight={i === 1 ? 700 : 400} fill="currentColor" opacity={i === 1 ? 1 : 0.7}>
                  {["previous", "current", "next"][i]}
                </text>
              </g>
            ))}
          </Svg>
          <figcaption className="muted small">{o.multiFrame ? "Also shown in the previous and the next frame" : "Not shown in the previous and the next frame"}</figcaption>
        </figure>
      )}
    </div>
  );
}
