x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      (
        set -m
        (
          trap 'echo "DEBUG:$?:$x"' DEBUG
          printf '%s\0' "25:$x:$i:$j"
          echo "err:$x" >&2
          trap - DEBUG
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
