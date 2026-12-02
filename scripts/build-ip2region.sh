#!/bin/sh
# Run with a local upstream data directory and its compiled Go xdb_maker.
set -eu
data=${1:?expected ip2region data directory}
maker=${2:?expected xdb_maker executable path}
out=$(dirname "$0")/../assets/ip2region
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for version in 4 6; do
    awk -F'|' 'BEGIN { OFS="|" } {
        code=$NF
        if (code=="CN" && $4=="香港特别行政区") code="HK"
        if (code=="CN" && $4=="澳门特别行政区") code="MO"
        if (code=="CN" && $4=="台湾省") code="TW"
        print $1,$2,code
    }' "$data/ipv${version}_source.txt" > "$tmp/countries.txt"
    "$maker" gen --src="$tmp/countries.txt" --dst="$tmp/v$version.xdb" --version="ipv$version" --log-level=error
done
mkdir -p "$out"
for version in 4 6; do mv "$tmp/v$version.xdb" "$out/country-v$version.xdb"; done
