// Cloudflare Pages worker in front of the Shortchange origin. Every request goes to the origin with
// the shared key, the caller's address and the public host. ORIGIN and ORIGIN_KEY are Pages secrets.
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const headers = new Headers(request.headers);
    headers.set("x-shortchange-origin", env.ORIGIN_KEY);
    headers.set("x-shortchange-client", request.headers.get("cf-connecting-ip") || "");
    headers.set("x-shortchange-host", url.host);
    const reading = request.method === "GET" || request.method === "HEAD";
    try {
      return await fetch(env.ORIGIN + url.pathname + url.search, {
        method: request.method,
        headers,
        body: reading ? undefined : request.body,
        redirect: "manual",
      });
    } catch (_) {
      return new Response("Shortchange is not reachable right now.", { status: 503 });
    }
  },
};
