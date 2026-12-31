x=ax
case "$x" in
  a*)
    (
      set -m
      (
        set -o pipefail
        {
          x+=z
          printf '%s\0' "33:$?:$x"
          (exit 1)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
