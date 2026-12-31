x=b
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        for i in 1 2 3; do
          x+=a
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          printf '%s\n' "11:$x:$v"
          (exit 3)
          trap - DEBUG
          if (( i > 1 )); then break; fi
        done
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 3
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
} || echo "fallback:$?"
exit "$?"
