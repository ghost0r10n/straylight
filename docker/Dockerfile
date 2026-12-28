# One locked-down Straylight computer (x86_64), with the released program.
# For a new release, change this line only: its version and the SHA-256 of the x86_64 file.
ARG VERSION=0.5.0-beta.2 SHA256=a0cde67437552296dcb84045d72c157fc3ac2858e6ee6464259979955e65ef99

FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS base

FROM base AS release
ARG VERSION SHA256
ADD --checksum=sha256:${SHA256} \
    https://github.com/ghost0r10n/straylight/releases/download/v${VERSION}/stray-v${VERSION}-linux-x86_64.tar.gz \
    /stray.tar.gz
RUN tar -xf /stray.tar.gz -C /opt --strip-components=1 --wildcards '*/stray'

# python3 serves the shared folder, socat publishes a loopback port.
FROM base
RUN apt-get update \
 && apt-get install -y --no-install-recommends python3 socat \
 && rm -rf /var/lib/apt/lists/*
COPY --from=release /opt/stray /usr/local/bin/stray
ARG VERSION
ENV STRAYLIGHT_FOLDER=/data STRAY_VERSION=${VERSION}
USER 1000:1000
