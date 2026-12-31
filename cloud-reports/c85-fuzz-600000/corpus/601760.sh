x=b
(
  (
    if [[ -n $x ]]; then
      v=$(
        for i in 1 2 3; do
          if [[ $x = b* ]]; then continue; fi
          case "$x$i" in
            a*)
              {
                read -r v
                printf '%s ' "97:$x:$v" >&2
                :
              } 2>out <<<"in-$x"
              echo "fd:$?"
              cat out
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          echo "iter:$?:$i"
        done
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
