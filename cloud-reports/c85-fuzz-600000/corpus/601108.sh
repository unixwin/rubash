x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    set -o pipefail
    {
      trap 'echo "RETURN:$?:$x"' RETURN
      (
        set -m
        (
          {
            read -r v
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              x+=a
              printf '<%s>\n' "13:$x"
              echo "err:$x" >&2
              if [[ $x = b* ]]; then break; fi
            done
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          cat out
          exit 0
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      trap - RETURN
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
