// SSR/prerender stub for `streamdown` (see vite.config.ts): the real
// package pulls in react-tweet, whose CSS module imports cannot be loaded
// by Node while React Router prerenders the SPA shell. Client builds use
// the real package.
import type { ReactNode } from 'react';

export function Streamdown(props: { children?: ReactNode; className?: string }) {
  return <div className={props.className}>{props.children}</div>;
}

export default Streamdown;