x=a
case "$x" in
  a*|b*)
    if (( $# == 0 )); then
      (
        (
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          outer() {
            local x=$1
            inner() {
              local v=$x
              {
                read -r v
                x+=z
                printf '%s\n' "5:$x:$i:$j"
                echo "err:$x" >&2
              } 3>out 2>&1 >&3 <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              return 0
            }
            inner a "$x" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer bx
          trap - RETURN
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
