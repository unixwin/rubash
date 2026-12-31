x=by
(
  (
    case "$x$i" in
      a*)
        for i in 1 2 3; do
          echo "iter:$?:$i"
          {
            read -r v
            printf '%s\n' "9:$x:$1:$#" >&2
            false
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i == 2 )); then continue; fi
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
