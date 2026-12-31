x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(
  set -m
  (
    {
      read -r v
      case "$x$i" in
        [ab]*)
          if (( $# == 0 )); then
            for ((i=1;i<=2;i++)); do
              if [[ $x = b* ]]; then break; fi
              printf '%s ' "47:$x" >&2
              false
              echo "iter:$?:$i"
            done
          else
            echo "no:$x"
          fi
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - RETURN
exit "$?"
