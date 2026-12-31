x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    ! false && {
      {
        (
          (
            {
              x+=z
              printf '%s\n' "74:$x:$1:$#"
              (( n % 2 ))
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } || echo "fallback:$?"
    return 0
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
