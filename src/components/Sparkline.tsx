// Hand-rolled SVG sparkline (no chart library). A ring buffer of samples plus an
// eased "render" buffer that chases it, drawn as a polyline + filled polygon.
// The rAF loop runs only while the line is still easing toward a new sample and
// stops once it settles — an always-on 60 fps loop per sparkline kept the
// renderer busy even when nothing changed. Reduced motion draws instantly.
import { useEffect, useRef } from 'react';

const SAMPLES = 60;
const reduceMotion = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;

export function Sparkline({ value, max = 100, color = 'var(--accent)' }: { value: number; max?: number; color?: string }) {
  const lineRef = useRef<SVGPolylineElement>(null);
  const areaRef = useRef<SVGPolygonElement>(null);
  const vals = useRef<number[]>(new Array(SAMPLES).fill(0));
  const render = useRef<number[]>(new Array(SAMPLES).fill(0));
  const raf = useRef(0);

  const draw = () => {
    let pts = '';
    for (let i = 0; i < SAMPLES; i++) {
      const x = (i / (SAMPLES - 1)) * 100;
      const y = 39 - (render.current[i] / max) * 37;
      pts += `${x.toFixed(1)},${y.toFixed(2)} `;
    }
    pts = pts.trim();
    lineRef.current?.setAttribute('points', pts);
    areaRef.current?.setAttribute('points', `0,40 ${pts} 100,40`);
  };

  // Each metrics tick shifts in a sample, then eases until settled.
  useEffect(() => {
    vals.current.shift();
    vals.current.push(Math.max(0, Math.min(max, value)));
    cancelAnimationFrame(raf.current);
    if (reduceMotion()) {
      render.current = [...vals.current];
      draw();
      return;
    }
    const frame = () => {
      let moving = false;
      for (let i = 0; i < SAMPLES; i++) {
        const d = vals.current[i] - render.current[i];
        if (Math.abs(d) > 0.05) { render.current[i] += d * 0.25; moving = true; } else render.current[i] = vals.current[i];
      }
      draw();
      if (moving) raf.current = requestAnimationFrame(frame);
    };
    raf.current = requestAnimationFrame(frame);
    // draw is stable for a given max; value/max are the real inputs.
  }, [value, max]);

  useEffect(() => () => cancelAnimationFrame(raf.current), []);

  return (
    <svg className="sm-spark" viewBox="0 0 100 40" preserveAspectRatio="none" style={{ ['--spark' as string]: color }}>
      <polygon ref={areaRef} points="" />
      <polyline ref={lineRef} points="" />
    </svg>
  );
}
