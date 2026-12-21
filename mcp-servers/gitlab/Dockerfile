
FROM node:24-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f AS builder

WORKDIR /build

COPY tsconfig.base.json package.json package-lock.json ./
COPY shared/package.json ./shared/
COPY gitlab/package.json ./gitlab/
RUN --mount=type=cache,target=/root/.npm npm ci --workspace=gitlab --ignore-scripts

COPY shared/src ./shared/src
COPY shared/tsconfig.json ./shared/
RUN npm run build --workspace=shared

COPY gitlab/src ./gitlab/src
COPY gitlab/tsconfig.json ./gitlab/
RUN npm run build --workspace=gitlab

RUN npm prune --omit=dev --workspace=gitlab --ignore-scripts

FROM node:24-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f

RUN apk add --no-cache curl tzdata

WORKDIR /app

COPY --from=builder /build/shared/dist ./shared/dist
COPY --from=builder /build/shared/package.json ./shared/
COPY --from=builder /build/node_modules ./node_modules

COPY --from=builder /build/gitlab/package.json ./
COPY --from=builder /build/gitlab/dist ./dist

RUN mkdir -p /tokens /project && chown -R node:node /tokens /project /app

USER node

HEALTHCHECK --interval=30s --timeout=10s --start-period=5s --retries=3 \
    CMD curl -sf http://localhost:3004/health || exit 1

EXPOSE 3004

ENV PORT=3004 \
    TOKENS_DIR=/tokens \
    PROJECT_CONFIG_PATH=/project/project.json \
    NODE_ENV=production

CMD ["node", "dist/index.js"]
