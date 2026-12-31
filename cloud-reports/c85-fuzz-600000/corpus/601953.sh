x=a
(
  (
    case "$x$1" in
      [ab]*)
        {
          printf '%s\n' "17:$x:$1:$#"
          (( n % 2 ))
        } >out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
