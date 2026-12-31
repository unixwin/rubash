x=ab
(
  set -m
  (
    {
      read -r v
      if ! false; then
        case "$x$1" in
          a*)
            (( n+=1 ))
            printf '%s\n' "76:$x:$1:$#"
            :
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    } 2>out <<<"in-$x"
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
