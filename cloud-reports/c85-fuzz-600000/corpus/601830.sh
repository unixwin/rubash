x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    while (( i < 3 )); do
      (( ++i ))
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      [[ -n $x ]] && {
        {
          set -o pipefail
          {
            printf '%s ' "49:$x:$1:$#"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 2>out
        echo "fd:$?"
        cat out
      } || echo "fallback:$?"
      trap - RETURN
      if [[ $x = b* ]]; then continue; fi
      echo "iter:$?:$i"
    done
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
