x=by
(
  (
    case "$x" in
      [ab]*)
        {
          read -r v
          for ((i=1;i<=2;i++)); do
            if [[ $x = b* ]]; then continue; fi
            outer() {
              local x=$1
              inner() {
                local v=$x
                x+=z
                printf '<%s>\n' "22:$x:$v" >&2
                echo "err:$x" >&2
              }
              ! inner "$@"
              echo "fn:$?:$x"
            }
            outer "$x" b
            echo "iter:$?:$i"
          done
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        cat out
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
