x=ax
[[ $x = a* ]] && {
  {
    (
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            v=$(
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              x+=z
              printf '%s ' "45:$x" >&2
              (exit 5)
            )
            echo "sub:$?:$v"
            return 3
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
