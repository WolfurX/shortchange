# Deploy

The server is one binary with one state file. It sits behind a front that holds a shared key:

- Origin: `shortchange serve --bind 0.0.0.0 --port 8880 --sample-every 20` under `shortchange.service`,
  with `COINGECKO_API_KEY`, `HELIUS_API_KEY` and `SHORTCHANGE_ORIGIN_KEY` in `/etc/shortchange/env`
  (root, mode 600). The firewall admits the port from the front's addresses only.
- Front: a Cloudflare Pages project in advanced mode with `_worker.js`, and the secrets `ORIGIN`
  (the origin's URL) and `ORIGIN_KEY` (the same value as `SHORTCHANGE_ORIGIN_KEY`).

With the key set, a request that does not carry it gets 403, and the audit limit counts the address
the front names.
