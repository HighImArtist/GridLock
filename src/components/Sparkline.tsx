// Hand-rolled SVG sparkline (no chart library). A ring buffer of samples plus a
// per-frame eased "render" buffer that chases it, drawn as a polyline + filled
// polygon. O(SAMPLES) per frame — trivially cheap. Push a new sample by updating
// the `value` prop; a single rAF loop eases toward it for buttery 60fps lines.
import { useEffect, useRef } from 'react';

const SAMPLES = 60;

export function Sparkline({ value, max = 100, color = 'var(--accent)' }: { value: number; max?: number; color?: string }) {
  const lineRef = useRef<SVGPolylineElement>(null);
  const areaRef = useRef<SVGPolygonElement>(null);
  const vals = useRef<number[]>(new Array(SAMPLES).fill(0));
  const render = useRef<number[]>(new Array(SAMPLES).fill(0));
  const target = useRef(0);

  // Latest value becomes the head sample on each metrics tick.
  useEffect(() => {
    target.current = Math.max(0, Math.min(max, value));
    vals.current.shift();
    vals.current.push(target.current);
  }, [value, max]);

  useEffect(() => {
    let raf = 0;
    const frame = () => {
      let pts = '';
      for (let i = 0; i < SAMPLES; i++) {
        render.current[i] += (vals.current[i] - render.current[i]) * 0.2;
        const x = (i / (SAMPLES - 1)) * 100;
        const y = 39 - (render.current[i] / max) * 37;
        pts += `${x.toFixed(1)},${y.toFixed(2)} `;
      }
      pts = pts.trim();
      lineRef.current?.setAttribute('points', pts);
      areaRef.current?.setAttribute('points', `0,40 ${pts} 100,40`);
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(raf);
  }, [max]);

  return (
    <svg className="sm-spark" viewBox="0 0 100 40" preserveAspectRatio="none" style={{ ['--spark' as string]: color }}>
      <polygon ref={areaRef} points="" />
      <polyline ref={lineRef} points="" />
    </svg>
  );
}
