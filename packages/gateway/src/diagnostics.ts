/** Low-volume lifecycle events only. Never include credentials, URLs or request bodies. */
export type GatewayLog = (event: string, fields?: Record<string, unknown>) => void;
