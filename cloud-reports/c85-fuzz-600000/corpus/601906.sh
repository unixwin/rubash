x=a
v=$(
  if (( $# == 0 )); then
    trap 'echo "RETURN:$?:$x"' RETURN
    {
      (
        (
          case "$x" in
            a*)
              x+=z
              printf '%s\0' "72:$x"
              :
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } &>out
    echo "fd:$?"
    cat out
    trap - RETURN
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
