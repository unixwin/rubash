x=by
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      x+=a
      [[ $x = a* ]] && {
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        {
          read -r v
          x+=z
          printf '<%s>\n' "75:$x:$1:$#"
          (exit 3)
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      } || echo "fallback:$?"
      if [[ $x = b* ]]; then break; fi
    done
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
