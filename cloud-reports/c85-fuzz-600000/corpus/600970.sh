x=b
! false && {
  case "$x" in
    a*)
      {
        read -r v
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "74:$?:$x"
            :
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
echo "end:$?:$x"
