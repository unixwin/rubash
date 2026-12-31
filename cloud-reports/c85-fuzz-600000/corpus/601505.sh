x=ax
trap 'echo "RETURN:$?:$x"' RETURN
{
  read -r v
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    for j in a b; do
      (
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              case "$x$i" in
                a*)
                  x+=z
                  printf '%s\n' "75:$x:$v" >&2
                  echo "err:$x" >&2
                ;;
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
              return 0
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then continue 2; fi
      :
    done
  done
} &>out <<<"in-$x"
echo "fd:$?"
cat out
trap - RETURN
