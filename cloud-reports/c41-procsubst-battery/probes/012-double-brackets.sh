motif=ab77
cat <(if [[ $motif =~ ([a-z]+)([0-9]+) ]]; then echo "${BASH_REMATCH[2]}"; fi)
