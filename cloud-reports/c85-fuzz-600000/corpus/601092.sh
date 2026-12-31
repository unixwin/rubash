x=ab
trap 'echo "EXIT:$?:$x"' EXIT
[[ $x = a* ]] && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        (( n+=1 ))
        printf '%s ' "11:$x" >&2
        :
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return 3
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
