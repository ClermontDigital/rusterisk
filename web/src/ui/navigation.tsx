// Moving between pages without loading the site again.

import {
  type AnchorHTMLAttributes,
  type MouseEvent,
  type ReactNode,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useSyncExternalStore,
} from "react";
import { flushSync } from "react-dom";

const MOVED = "rusterisk:moved";

function subscribe(listener: () => void): () => void {
  addEventListener("popstate", listener);
  addEventListener(MOVED, listener);
  return () => {
    removeEventListener("popstate", listener);
    removeEventListener(MOVED, listener);
  };
}

export function usePath(): string {
  return useSyncExternalStore(subscribe, () => location.pathname);
}

export function navigate(path: string): void {
  if (path === location.pathname) return;
  history.pushState(null, "", path);
  scrollTo(0, 0);
  dispatchEvent(new Event(MOVED));
}

type LinkProps = AnchorHTMLAttributes<HTMLAnchorElement> & { href: string; children: ReactNode };

export function Link({ href, children, ...rest }: LinkProps) {
  const follow = (event: MouseEvent) => {
    // Opening in a new tab or window is left to the browser.
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    event.preventDefault();
    navigate(href);
  };
  return (
    <a {...rest} href={href} onClick={follow}>
      {children}
    </a>
  );
}

/**
 * For when the button that opened a dialog has gone with what it was for. The focus would go
 * nowhere, and the keyboard and a screen reader would start again at the top of the site.
 */
export function closeAndFocusTitle(close: () => void): void {
  closeAndFocus(close, document.querySelector<HTMLElement>("main h1"));
}

/** The same, for a part of a page with a heading of its own. */
export function closeAndFocus(close: () => void, heading: HTMLElement | null): void {
  // At once, because the dialog gives the focus back to that button when it closes.
  flushSync(close);
  heading?.focus();
}

export function focusTitle(): void {
  document.querySelector<HTMLElement>("main h1")?.focus();
}

/** For what can go while something in it has the focus. The title of the page has it then. */
export function useFocusTitleAfter<T extends HTMLElement>(): RefObject<T | null> {
  const element = useRef<T>(null);
  useLayoutEffect(() => {
    const { current } = element;
    return () => {
      if (current?.contains(document.activeElement)) focusTitle();
    };
  }, []);
  return element;
}

/**
 * For what takes the place of a button that goes when it is pressed. If the focus went with it,
 * this takes it, so that the keyboard starts from here and a screen reader reads what is new.
 */
export function useLostFocus<T extends HTMLElement>(): RefObject<T | null> {
  const element = useRef<T>(null);
  useEffect(() => {
    if ((document.activeElement ?? document.body) === document.body) element.current?.focus();
  }, []);
  return element;
}

let isFirstPage = true;

interface TitleProps {
  /** For the browser's tab. */
  title: string;
  children?: ReactNode;
  className?: string;
}

/**
 * The heading of a page. After a move it takes the focus, so that a screen reader says where the
 * person is now, and the keyboard starts from there.
 */
export function PageTitle({ title, children, className }: TitleProps) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    document.title = `${title} - Rusterisk`;
  }, [title]);
  useEffect(() => {
    if (!isFirstPage) heading.current?.focus({ preventScroll: true });
    isFirstPage = false;
  }, []);
  return (
    <h1 ref={heading} tabIndex={-1} className={className}>
      {children ?? title}
    </h1>
  );
}
