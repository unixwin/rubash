#!/usr/bin/env bash
# Estimate argument slots for a batch of jobs. The first pair gives the
# copy count. Audit mode also emits each argc and argv as NUL-ended fields.
enqueue() {
    (( slots += $# * $2 ))
}
if [[ $1 == audit ]]; then
    enqueue() {
        printf '%s\0' "$#" "$@"
        (( slots += $# * $2 ))
    }
fi

# Each line requests one identical batch. Replacing 24 arguments with 12
# on the next iteration exercises both growth and truncation.
while IFS= read -r request; do
    slots=0
    for ((job = 1; job <= 128; job++)); do
        set -- --copies 1 --name "cli-$job" --target 'linux x64' \
            --label '' --include '*.so' --output 'cli builds'
        enqueue "$@"
        set -- --copies 2 --name "gui-$job" --target 'linux arm64' \
            --label 'nightly build' --include 'assets/[ab]*' --output 'ui builds' \
            --format tar --mode archive --owner '-team' \
            --tag "rev $job" --source 'local\cache' --note ''
        enqueue "$@"
    done
    echo "$slots"
done
