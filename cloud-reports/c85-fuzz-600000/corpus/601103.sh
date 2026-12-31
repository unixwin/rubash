x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    (
      set -m
      (
        set -o pipefail
        {
          printf '<%s>\n' "45:$?:$x" >&2
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
    return 3
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
