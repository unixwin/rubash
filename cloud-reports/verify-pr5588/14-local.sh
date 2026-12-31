probe() {
    local RANDOM
    printf 'local=[%s]\n' "${!RANDOM*}"
    RANDOM=1
    printf 'assigned=[%s]\n' "${!RANDOM*}"
}
probe
printf 'outer=[%s]\n' "${!RANDOM*}"
