x=a
(
  (
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        {
          case "$x" in
            [ab]*)
              (( n+=1 ))
              printf '%s\0' "16:$x:$1:$#"
              false
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } &>out
        echo "fd:$?"
        cat out
        if (( i > 1 )); then continue 2; fi
        :
      done
    done
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
