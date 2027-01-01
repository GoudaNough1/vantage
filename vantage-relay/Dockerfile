FROM gcr.io/distroless/cc-debian13:nonroot
COPY target/release/vantage-relay /vantage-relay
COPY vantage-relay/page /page
COPY programs/vantage.exe /Vantage.exe
ENV PAGE_DIR=/page PROGRAM=/Vantage.exe PORT=8080
EXPOSE 8080
ENTRYPOINT ["/vantage-relay"]
