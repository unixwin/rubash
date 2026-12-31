x=a
(
  set -m
  (
    if [[ -n $x ]]; then
      {
        v=$(
          case "$x$1" in
            a*)
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              x+=z
              printf '%s\n' "7:$x:$1:$#"
              :
              trap - RETURN
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        )
        echo "sub:$?:$v"
      } &>out
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
