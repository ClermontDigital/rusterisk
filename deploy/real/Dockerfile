# Stand-ins for the images of an installation, only for run.sh in this folder. Nothing of the real
# programs is in them. The same alpine as in server/Dockerfile.
FROM alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f AS plain
COPY --chmod=0755 rusterisk-server /usr/local/bin/rusterisk-server
# What makes one image another: the name that the test knows it by, what it stands in for, the
# newest migration that it knows, how long it has to run before it counts as healthy, and after how
# many seconds it ends by itself.
ARG NAME
ARG KIND=server
ARG RELEASE=1
ARG HEALTHY_AFTER=0
ARG ENDS_AFTER=
ENV NAME=$NAME KIND=$KIND RELEASE=$RELEASE HEALTHY_AFTER=$HEALTHY_AFTER ENDS_AFTER=$ENDS_AFTER
USER 10001:10001
ENTRYPOINT ["rusterisk-server"]

# With the health check that the image of the server has. The server, engine, phones and web get
# it, because the scripts wait until Docker says that the new container is healthy, and then ask.
FROM plain AS checked
HEALTHCHECK --interval=30s --timeout=5s --start-period=180s --start-interval=1s \
  CMD ["rusterisk-server", "healthcheck"]
