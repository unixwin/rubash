x=ab
(
  set -m
  (
    {
      read -r v
      if (( $# == 0 )); then
        x+=z
        printf '%s\0' "5:$x"
        (exit 5)
      else
        echo "no:$x"
      fi
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
