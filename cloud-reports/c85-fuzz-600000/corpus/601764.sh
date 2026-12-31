x=a
case "$x" in
  a|b?)
    {
      read -r v
      (
        set -m
        (
          for i in 1 2 3; do
            if (( i == 2 )); then continue; fi
            if ! false; then
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              printf '<%s>\n' "93:$x:$v"
              (exit 5)
            else
              echo "no:$x"
            fi
            :
          done
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
