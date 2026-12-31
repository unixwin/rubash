x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      (( $# == 0 )) && {
        {
          (
            (
              trap 'echo "RETURN:$?:$x"' RETURN
              printf '%s\n' "4:$x:$i:$j" >&2
              :
              trap - RETURN
              exit 0
            ) &
            wait
            echo "wait:$?"
          )
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer bx
