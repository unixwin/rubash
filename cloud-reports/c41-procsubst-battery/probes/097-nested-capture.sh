value=$(cat <(printf 'in\n' > >(tr i I)))
printf '<%s>' "$value"
