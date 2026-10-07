FROM node:22-slim AS build
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY vite.config.js index.html ./
COPY src ./src
# Built by `npm run build:vega` (wasm-pack) before deploying, like public/crs.
COPY vega-pkg ./vega-pkg
COPY vega-pkg-mt ./vega-pkg-mt
COPY scripts ./scripts
# public/crs is populated by `npm run fetch-crs` before deploying, so the image
# build itself makes no network calls for the CRS.
COPY public ./public
RUN npm run build

FROM node:22-slim
WORKDIR /app
ENV NODE_ENV=production PORT=8080
COPY --from=build /app/dist ./dist
COPY server.mjs ./
EXPOSE 8080
CMD ["node", "server.mjs"]
