// SSR/prerender stub for `react-tweet` (see vite.config.ts): the real
// package imports CSS modules that Node cannot load while React Router
// prerenders the SPA shell. Client builds use the real package.
export function Tweet() {
  return null;
}

export function EmbeddedTweet() {
  return null;
}

export function TweetNotFound() {
  return null;
}

export function TwitterTweetCard() {
  return null;
}

export default Tweet;