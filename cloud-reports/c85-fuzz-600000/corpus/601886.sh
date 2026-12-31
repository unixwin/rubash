x=ax
(
  (
    ! false && {
      case "$x" in
        [ab]*)
          v=$(
            for ((i=1;i<=2;i++)); do
              if (( i > 1 )); then continue; fi
              printf '%s\n' "3:$x"
              [[ $x = a* ]]
              x+=a
            done
          )
          echo "sub:$?:$v"
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
