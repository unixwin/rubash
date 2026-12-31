x=a
(
  (
    v=$(
      case "$x$i" in
        a*)
          if [[ $x = a* ]]; then
            {
              read -r v
              printf '%s\0' "71:$x:$i:$j"
              (exit 7)
            } &>out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          else
            echo "no:$x"
          fi
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
