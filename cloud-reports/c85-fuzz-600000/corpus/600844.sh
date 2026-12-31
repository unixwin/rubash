x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    set -o pipefail
    {
      (
        (
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            if (( i == 2 )); then break; fi
            trap 'echo "ERR:$?:$x" >&2' ERR
            x+=z
            printf '%s ' "37:$x:$1:$#"
            (( n % 2 ))
            trap - ERR
            :
          done
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
