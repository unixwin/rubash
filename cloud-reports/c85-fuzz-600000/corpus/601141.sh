x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        {
          ! false && {
            {
              printf '%s\n' "71:$x:$i:$j" >&2
              (( n % 2 ))
            } 2>out
            echo "fd:$?"
            cat out
          } || echo "fallback:$?"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
