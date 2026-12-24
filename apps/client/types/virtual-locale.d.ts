declare module 'virtual:emayl-locale/*' {
  const messages: Record<string, (inputs?: unknown) => string>;
  export default messages;
}
