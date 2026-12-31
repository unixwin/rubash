x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    [[ $x = a* ]] && {
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      {
        (
          set -m
          (
            x+=z
            printf '%s ' "65:$?:$x"
            [[ $x = a* ]]
            exit "$?"
          ) &
          wait %1
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - DEBUG
    } || echo "fallback:$?"
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
