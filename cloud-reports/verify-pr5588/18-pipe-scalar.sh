PIPESTATUS=41
printf 'scalar=[%s] value=%s\n' "${!PIPESTAT*}" "$PIPESTATUS"
