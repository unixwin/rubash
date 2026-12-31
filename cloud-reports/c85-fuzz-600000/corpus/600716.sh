x=ax
for i in 1 2 3; do
  for j in a b; do
    echo "iter:$?:$i"
    case "$x$1" in
      a*|b*)
        (
          set -m
          (
            if [[ $x = a* ]]; then
              set -T
              trap 'echo "RETURN:$?:$x"' RETURN
              x+=z
              printf '%s\0' "29:$x:$i:$j"
              echo "err:$x" >&2
              trap - RETURN
            else
              echo "no:$x"
            fi
            exit "$?"
          ) &
          wait %1
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then continue 2; fi
  done
done
