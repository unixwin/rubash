x=ab
(
  (
    set -o pipefail
    {
      case "$x" in
        [ab]*)
          (( n+=1 ))
          printf '%s ' "90:$?:$x"
          false
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
