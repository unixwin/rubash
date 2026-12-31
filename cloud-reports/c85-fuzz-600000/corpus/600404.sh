x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      (( $# == 0 )) && {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          if (( i > 1 )); then break; fi
          {
            x+=z
            printf '<%s>\n' "9:$?:$x" >&2
            echo "err:$x" >&2
          } >>out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          x+=a
        done
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
