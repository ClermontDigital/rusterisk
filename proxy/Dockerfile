# nginx in two roles, chosen by the command: "proxy" and "relay". See
# "Containers" and "Running on a real network" in docs/ARCHITECTURE.md.
#
# The image is named by digest too, so that a tag that moves cannot change what
# is built. To update it, change the tag and the digest together. nginx's module
# for certificates is part of it.
FROM nginx:1.30.9-alpine@sha256:83cc137be6094da4a311e2882a048eb15d463ff06250f4c05dd611d27468bdce AS image
# The volume for certificates takes its owner and mode from this.
RUN install -d -o 10003 -g 10003 -m 0700 /data
COPY nginx.conf relay.conf /etc/nginx/
COPY entrypoint.sh /usr/local/bin/
USER 10003:10003
EXPOSE 8443
# To nginx this means "stop now". The signal of the base image means "wait for
# every WebSocket to end", which can take days.
STOPSIGNAL SIGTERM
ENTRYPOINT ["entrypoint.sh"]
CMD ["proxy"]


FROM image AS test
USER root
RUN apk add --quiet --no-cache openssl \
 && install -d -o 10003 -g 10003 -m 0700 /run/proxy /certificate /sockets/ami /sockets/ws
USER 10003:10003
RUN --mount=type=bind,target=/src /src/tests/entrypoint.sh /usr/local/bin/entrypoint.sh


FROM image
# Makes Docker run the tests above. Nothing of them is in this image.
RUN --mount=type=bind,from=test,target=/test true
