#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::context_rules;
    use serde_json::json;

    fn args(device: &str, gui: &str, end: &str, exe: &str) -> Vec<String> {
        [
            "--device",
            device,
            "--gui-env",
            gui,
            "--deadline",
            end,
            "--",
            exe,
            "--sample",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn rejects_untrusted_arguments_and_expired_authorization() {
        for dev in [
            "../x",
            "..",
            ".",
            "-a",
            "foo bar",
            "eth0;drop",
            "abcdefghijklmnop",
        ] {
            assert!(
                Request::parse(&args(dev, "{}", "170", "app"), 100.).is_err(),
                "{dev}"
            );
        }
        for end in ["NaN", "inf", "0", "99.9", "100", "220.1"] {
            assert!(
                Request::parse(&args("eth0", "{}", end, "app"), 100.).is_err(),
                "{end}"
            );
        }
        for gui in [
            r#"{"LD_PRELOAD":"x"}"#,
            r#"{"DISPLAY":"\u0000"}"#,
            "[]",
            r#"{"DISPLAY":2}"#,
        ] {
            assert!(Request::parse(&args("eth0", gui, "185", "app"), 100.).is_err());
        }
        let mut dup = args("eth0", "{}", "185", "app");
        dup.splice(0..0, ["--device".into(), "other".into()]);
        assert!(Request::parse(&dup, 100.).is_err());
        assert!(Request::parse(&args("eth0", "{}", "185", "--debug"), 100.).is_err());
        let r = Request::parse(
            &args("enp0s3", r#"{"DISPLAY":":0"}"#, "185.5", "/tmp/app"),
            100.,
        )
        .unwrap();
        assert_eq!(r.argv, ["/tmp/app", "--sample"]);
        for id in ["0", "999", "-1", "4294967295", "0x1000", "+1000"] {
            assert!(desktop_uid(id).is_err());
        }
        assert_eq!(desktop_uid("1000").unwrap(), 1000);
    }

    #[test]
    fn egress_option_is_validated() {
        let base = args("eth0", "{}", "185", "app");
        assert_eq!(
            Request::parse(&base, 100.).unwrap().egress,
            EgressMode::Auto
        );
        for (v, want) in [("vpn", EgressMode::Vpn), ("direct", EgressMode::Direct)] {
            let mut a = base.clone();
            a.splice(0..0, ["--egress".into(), v.into()]);
            assert_eq!(Request::parse(&a, 100.).unwrap().egress, want);
        }
        let mut a = base.clone();
        a.splice(0..0, ["--egress".into(), "both".into()]);
        assert!(Request::parse(&a, 100.).is_err());
    }

    #[test]
    fn private_allocations_avoid_overlaps_and_exhaustion() {
        let routes = vec![
            json!({"dst":"default"}),
            json!({"dst":"10.203.0.0/16"}),
            json!({"dst":"10.204.0.2"}),
        ];
        assert_eq!(
            allocate_subnet(&routes).unwrap().to_string(),
            "10.204.1.0/30"
        );
        assert!(allocate_subnet(&[json!({"dst":"10.0.0.0/8"})]).is_err());
        assert!(allocate_subnet(&[json!({"dst":"garbage"})]).is_err());
    }

    #[test]
    fn forwarded_and_host_lookups_honor_input_interface_policy() {
        let rules = vec![
            json!({"priority":90,"src":"all","iif":"rs123","table":30001}),
            json!({"priority":32766,"table":"main"}),
        ];
        assert_eq!(context_rules(rules.clone(), None).unwrap().len(), 1);
        let scoped = context_rules(rules, Some("rs123")).unwrap();
        assert_eq!(scoped[0], json!({"priority":90,"src":"all","table":30001}));
        let inverted = vec![json!({"priority":90,"not":true,"iif":"elsewhere","table":30002})];
        assert!(context_rules(inverted, Some("rs123")).is_err());
    }

    #[test]
    fn tunnel_classification_requires_general_public_egress() {
        assert_eq!(
            classify("wg0", true, false, true).unwrap(),
            Some("wg0".into())
        );
        assert_eq!(classify("eth0", false, true, true).unwrap(), None);
        assert!(classify("wg0", true, false, false).is_err());
        assert!(classify("eth0", false, true, false).is_err());
        assert!(classify("mystery", false, false, true).is_err());
    }

    #[test]
    fn forward_exceptions_are_scoped_to_the_session() {
        let app = "10.203.0.2".parse().unwrap();
        let one = std::collections::BTreeSet::from(["wlan0"]);
        assert_eq!(forward_exceptions("rs12", "rs_12", app, &one).len(), 2);
        let two = std::collections::BTreeSet::from(["wlan0", "wg0"]);
        let specs = forward_exceptions("rs12", "rs_12", app, &two);
        assert_eq!(specs.len(), 4);
        for spec in &specs {
            let line = spec.join(" ");
            assert!(spec.iter().any(|a| a == "rs12"), "{line}");
            assert!(spec.iter().any(|a| a == "10.203.0.2/32"), "{line}");
            assert!(line.contains("--comment route-switcher:rs_12"), "{line}");
            assert!(line.ends_with("-j ACCEPT"), "{line}");
        }
        for pair in specs.chunks(2) {
            assert!(pair[1].join(" ").contains("--ctstate RELATED,ESTABLISHED"));
        }
    }

    #[test]
    fn firewall_scopes_lan_and_nat_and_ends_with_closed_forwarding() {
        let lan = vec!["192.168.3.0/24".parse().unwrap()];
        let script = firewall(
            "rs_01234567",
            "owner",
            23,
            4,
            9,
            "10.203.0.2".parse().unwrap(),
            &lan,
        );
        for line in script
            .lines()
            .filter(|l| l.contains("oif 4") && (l.contains("masquerade") || l.ends_with(" accept")))
        {
            assert!(line.contains("ip daddr 192.168.3.0/24"), "{line}");
        }
        assert!(script.lines().any(|l| l.contains("iif 23 ip saddr 10.203.0.2") && l.contains("oif 9 masquerade")));
        assert!(script.lines().any(|l| l.ends_with("iif 23 drop")));
        assert!(script.lines().any(|l| l.ends_with("oif 23 drop")));
        assert!(script.starts_with("create table inet rs_01234567"));
    }

    #[test]
    fn cleanup_routes_address_only_individually_created_entries() {
        let route = Route::new("30203", &["unreachable", "default", "metric", "32760"]);
        assert_eq!(
            route.command("del"),
            [
                "-4",
                "route",
                "del",
                "table",
                "30203",
                "unreachable",
                "default",
                "metric",
                "32760"
            ]
        );
    }

    #[test]
    fn privileged_children_receive_fixed_executable_and_clean_environment() {
        let cmd = root_cmd(Tool::Ip);
        assert!(cmd.get_program().to_str().unwrap().starts_with("/usr/"));
        let env = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|_| k.to_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(env, ["LC_ALL", "PATH"]);
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
    }

    #[test]
    fn split_vpn_defaults_do_not_reserve_all_private_space() {
        let routes = [
            json!({"dst":"0.0.0.0/1"}),
            json!({"dst":"128.0.0.0/1"}),
            json!({"dst":"10.203.0.0/24"}),
        ];
        assert_eq!(
            allocate_subnet(&routes).unwrap().to_string(),
            "10.203.1.0/30"
        );
    }

    #[test]
    fn physical_lan_exceptions_need_connected_addresses_on_selected_adapter() {
        let addrs = [
            json!({"ifname":"enp4","addr_info":[{"family":"inet","local":"192.168.3.8","prefixlen":24}]}),
        ];
        let routes = [
            json!({"dev":"enp4","dst":"default","gateway":"192.168.3.1"}),
            json!({"dev":"enp4","scope":"link","dst":"0.0.0.0/1"}),
            json!({"dev":"enp4","scope":"link","dst":"192.168.3.0/24"}),
            json!({"dev":"wlan0","scope":"link","dst":"172.16.0.0/16"}),
        ];
        assert_eq!(
            connected_lan("enp4", &routes, &addrs).unwrap(),
            ["192.168.3.0/24".parse::<Ipv4Net>().unwrap()]
        );
    }

    #[test]
    fn cleanup_preserves_unowned_and_replaced_dns_directory() {
        let temp = tempfile::tempdir().unwrap();
        let mut s = Session::new().unwrap();
        s.conf = temp.path().join("config");
        fs::create_dir(&s.conf).unwrap();
        // An existing directory is never owned just because its name matches.
        s.cleanup().unwrap();
        CreatedObject::pin(&mut s.config, &s.conf, true).unwrap();
        fs::rename(&s.conf, temp.path().join("original")).unwrap();
        fs::create_dir(&s.conf).unwrap();
        let dns = s.conf.join("resolv.conf");
        fs::write(&dns, "untouched").unwrap();
        s.resolv = true;
        let warning = s.cleanup().expect_err("report the retained replacement");
        assert!(warning.contains(s.conf.to_str().unwrap()));
        assert_eq!(fs::read_to_string(dns).unwrap(), "untouched");
    }

    #[test]
    fn created_resources_retry_on_the_pinned_object_and_name_uncertain_paths() {
        for directory in [true, false] {
            for fault in ["transient", "persistent", "replacement", "unavailable pin"] {
                let temp = tempfile::tempdir().unwrap();
                let path = temp.path().join(if directory {
                    "etc-netns-rs-fixture"
                } else {
                    "rs-fixture"
                });
                let create = || {
                    if directory {
                        fs::create_dir(&path)
                    } else {
                        fs::write(&path, "namespace fixture")
                    }
                };
                if fault != "unavailable pin" {
                    create().unwrap();
                }
                let mut tracked = None;
                let captured = CreatedObject::pin(&mut tracked, &path, directory);
                if fault == "unavailable pin" {
                    assert!(captured.err().unwrap().contains(path.to_str().unwrap()));
                    create().unwrap();
                    let error = tracked.as_ref().unwrap().verify().err().unwrap();
                    assert!(error.contains(path.to_str().unwrap()));
                    assert!(path.exists());
                    continue;
                }
                let tracked = captured.unwrap();
                let mut attempts = 0;
                let result = tracked.verify_with(|fd| {
                    attempts += 1;
                    if attempts == 1 && fault == "replacement" {
                        fs::rename(&path, temp.path().join("original")).unwrap();
                        create().unwrap();
                    }
                    if attempts == 1 || fault == "persistent" {
                        Err(io::Error::other("fixture identity failure"))
                    } else {
                        fd.metadata()
                    }
                });
                assert!(attempts > 1);
                if fault == "transient" {
                    assert!(result.unwrap() == identity(&path).unwrap());
                } else {
                    assert!(result.err().unwrap().contains(path.to_str().unwrap()));
                    assert!(path.exists());
                    if fault == "replacement" {
                        assert!(tracked.verify().is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn cleanup_names_unpinned_namespace_and_config_without_adopting_replacements() {
        let temp = tempfile::tempdir().unwrap();
        let mut s = Session::new().unwrap();
        s.conf = temp.path().join(&s.ns);
        let ns_path = temp.path().join(format!("handle-{}", s.ns));
        assert!(CreatedObject::pin(&mut s.namespace, &ns_path, false).is_err());
        assert!(CreatedObject::pin(&mut s.config, &s.conf, true).is_err());
        fs::write(&ns_path, "replacement").unwrap();
        fs::create_dir(&s.conf).unwrap();
        let retained = s.cleanup().unwrap_err();
        assert!(retained.contains(ns_path.to_str().unwrap()));
        assert!(retained.contains(s.conf.to_str().unwrap()));
        assert_eq!(fs::read_to_string(ns_path).unwrap(), "replacement");
        assert!(s.conf.is_dir());
    }

    #[test]
    fn pidfd_checks_namespace_and_start_time_without_signaling() {
        let pid = std::process::id();
        let ns = identity(Path::new("/proc/self/ns/net")).unwrap();
        let ticks = start_ticks(pid).unwrap();
        assert!(namespace_process(pid, ns, Some(ticks)).is_some());
        assert!(namespace_process(pid, ns, Some(ticks + 1)).is_none());
        assert!(namespace_process(pid, Identity(1, 1), Some(ticks)).is_none());
        assert!(pidfd(1).is_err());
    }

    #[test]
    fn marked_peer_exception_requires_single_numeric_ipv4_peer_and_nonzero_mark() {
        assert_eq!(
            peer_mark("pubkey 1.2.3.4:51820", "0xca6c"),
            Some(("1.2.3.4".parse().unwrap(), 51820))
        );
        for peers in [
            "a 1.2.3.4:51820\nb 1.2.3.5:999",
            "a peer.example:999",
            "a 1.2.3.4:0",
            "a (none)",
        ] {
            assert!(peer_mark(peers, "22").is_none());
        }
        for mark in ["off", "0", "0x100000000", ""] {
            assert!(peer_mark("a 1.2.3.4:51820", mark).is_none());
        }
    }

    #[test]
    fn forwarded_proof_injects_both_flow_selectors_into_every_lookup() {
        let mut count = 0;
        let result = verify_ipv4_flow(
            "wg7",
            None,
            Some(("rs12", "10.203.0.2".parse().unwrap())),
            |args| {
                if args.contains(&"rule") {
                    return Ok(vec![
                        json!({"priority":90,"src":"all","iif":"rs12","table":"30099"}),
                        json!({"priority":32766,"table":"main"}),
                    ]);
                }
                if args.contains(&"fibmatch") {
                    assert_eq!(&args[6..], ["from", "10.203.0.2", "iif", "rs12"]);
                    count += 1;
                }
                Ok(vec![json!({"dst":"default","dev":"wg7","table":30099})])
            },
        )
        .unwrap();
        assert!(result && count > 2);
    }

    #[test]
    fn broadcast_singletons_require_effective_local_table_and_link_scope_in_both_contexts() {
        let broadcast = json!({"dst":"198.51.100.255","scope":"link","type":"broadcast","table":"local","dev":"eth0"});
        let default = json!({"dst":"default","dev":"eth0"});
        for forward in [None, Some(("rs12", "10.203.0.2".parse().unwrap()))] {
            for (field, value, expected) in [
                ("table", json!("local"), true),
                ("table", json!(255), true),
                ("table", json!("main"), false),
                ("scope", json!("global"), false),
                ("dst", json!("198.51.100.0/24"), false),
                ("type", json!("unicast"), false),
            ] {
                let mut effective = broadcast.clone();
                effective[field] = value;
                if field == "type" {
                    effective["dev"] = json!("elsewhere");
                }
                let verdict = verify_ipv4_flow("eth0", None, forward, |args| match args {
                    ["-j", "-4", "rule", "show"] => {
                        Ok(vec![json!({"table":"local"}), json!({"table":"main"})])
                    }
                    ["-j", "-4", "route", "show", "table", "all"] => {
                        Ok(vec![default.clone(), broadcast.clone()])
                    }
                    ["-j", "-4", "route", "get", "fibmatch", addr, rest @ ..] => {
                        if forward.is_some() {
                            assert_eq!(rest, ["from", "10.203.0.2", "iif", "rs12"]);
                        } else {
                            assert!(rest.is_empty());
                        }
                        Ok(vec![if *addr == "198.51.100.255" {
                            effective.clone()
                        } else {
                            default.clone()
                        }])
                    }
                    _ => panic!("unexpected {args:?}"),
                })
                .unwrap();
                assert_eq!(verdict, expected, "{effective} {forward:?}");
            }
        }
    }

    #[test]
    fn protected_route_plan_has_terminal_default_and_directed_lan() {
        let lan = ["192.168.3.0/24".parse().unwrap()];
        let routes = plan_routes("30999", "enp4", Some("wg0"), None, &lan).unwrap();
        let commands = routes.iter().map(|r| r.command("add")).collect::<Vec<_>>();
        assert_eq!(
            commands[0],
            [
                "-4",
                "route",
                "add",
                "table",
                "30999",
                "unreachable",
                "default",
                "metric",
                "32760"
            ]
        );
        assert_eq!(
            commands[1],
            [
                "-4", "route", "add", "table", "30999", "default", "dev", "wg0", "metric", "10"
            ]
        );
        assert_eq!(
            commands[2],
            [
                "-4",
                "route",
                "add",
                "table",
                "30999",
                "192.168.3.0/24",
                "dev",
                "enp4",
                "scope",
                "link"
            ]
        );
        assert!(plan_routes("30999", "enp4", None, None, &lan).is_err());
    }

    #[test]
    fn firewall_identity_requires_the_named_family_table_handle() {
        let listing = json!({"nftables":[{"metainfo":{"version":"1"}},{"table":{"family":"inet","name":"rs_abc","handle":42}},{"chain":{"family":"inet","table":"rs_abc","handle":5}}]});
        assert_eq!(table_handle(&listing, "rs_abc").unwrap(), 42);
        assert!(table_handle(&listing, "other").is_err());
    }

    #[test]
    fn ordinary_dns_replaces_resolve_first_and_verifies_both_effective_mounts() {
        let host =
            "passwd: files systemd\nhosts: resolve [!UNAVAIL=return] files dns\ngroup: files\n";
        assert_eq!(
            nss_config(host),
            "passwd: files systemd\ngroup: files\nhosts: files dns\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let etc = dir.path().join("etc");
        fs::create_dir(&etc).unwrap();
        let mut ids = Vec::new();
        for (f, data) in [
            ("nsswitch.conf", nss_config(host)),
            ("resolv.conf", "nameserver 10.1.2.3\n".into()),
        ] {
            let src = dir.path().join(f);
            fs::write(&src, data).unwrap();
            ids.push(identity(&src).unwrap());
            fs::hard_link(src, etc.join(f)).unwrap();
        }
        let mount = ResolverMounts {
            nss: ids[0],
            dns: ids[1],
        };
        mount.verify(&etc).unwrap();
        fs::remove_file(etc.join("nsswitch.conf")).unwrap();
        fs::write(etc.join("nsswitch.conf"), host).unwrap();
        assert!(mount.verify(&etc).is_err());
    }
    #[test]
    fn final_nss_declaration_overrides_later_glibc_hosts_forms_and_preserves_databases() {
        let original = "passwd: files\nhosts: files resolve\ngroup: files\\\nservices: files\nhosts resolve [!UNAVAIL=return] dns";
        let cfg = nss_config(original);
        assert!(cfg.ends_with("\nhosts: files dns\n"));
        assert!(
            cfg.contains("passwd: files\n") && cfg.contains("group: files\\\nservices: files\n")
        );
    }
    #[test]
    fn changed_mac_on_original_index_and_surviving_tasks_keep_all_protection() {
        let mut session = Session::new().unwrap();
        session.mac = "02:00:00:00:00:37".into();
        session.veth = Some(37);
        session.created_veth = true;
        let link = json!({"ifname":session.host,"ifindex":37,"address":"02:ff:ff:ff:00:11","linkinfo":{"info_kind":"veth"}});
        let owned = recover_owned(session.veth, || {
            owned_link(std::slice::from_ref(&link), &session.host, &session.mac)
        });
        let isolated = session.isolate_created_veth(owned, &mut Vec::new());
        assert!(
            !isolated,
            "The old interface index still exists with an altered MAC"
        );
        let retained = cleanup_decision(isolated, false);
        assert!(!retained.remove_protection && !retained.remove_namespace);
        let empty = cleanup_decision(isolated, true);
        assert!(empty.remove_protection && empty.remove_namespace);
    }

    #[test]
    fn direct_public_routing_requires_verified_xfrm_policy_and_fails_closed() {
        assert!(direct_xfrm(Ok(String::new())).is_ok());
        let private = "src 0.0.0.0/0 dst 100.64.0.0/10\n    dir out priority 100\n    tmpl src 1.2.3.4 dst 5.6.7.8\n";
        assert!(direct_xfrm(Ok(private.into())).is_ok());
        for s in [
            "src 192.0.2.1/32 dst 0.0.0.0/0\n    dir out priority 100",
            "src 0.0.0.0/0 dst 8.8.8.8/32\n    dir fwd priority 1",
            "unknown policy format",
            "src 0.0.0.0/0 dst 10.0.0.0/8\n    dir mystery",
        ] {
            assert!(direct_xfrm(Ok(s.into())).is_err());
        }
        assert!(
            direct_xfrm(Ok(
                "src 0.0.0.0/0 dst 10.0.0.0/8\n    dir out priority 1\n    unknown record".into()
            ))
            .is_err()
        );
        assert!(direct_xfrm(Err("permission denied".into())).is_err());
    }
    #[test]
    fn unchanged_interface_index_cannot_hide_changed_physical_prefixes() {
        let old = ["192.168.11.0/24".parse().unwrap()];
        let routes = [json!({"dev":"enp4","scope":"link","dst":"192.168.12.0/24"})];
        let addrs = [
            json!({"ifindex":23,"ifname":"enp4","addr_info":[{"family":"inet","local":"192.168.12.6","prefixlen":24}]}),
        ];
        assert!(verify_lan("enp4", &old, &routes, &addrs).is_err());
    }
    #[test]
    fn transient_identity_reads_recover_but_replaced_objects_survive() {
        let own = json!({"nftables":[{"table":{"name":"rs_a","family":"inet","handle":27,"comment":"ownership-token"}}]});
        let other = json!({"nftables":[{"table":{"name":"rs_a","family":"inet","handle":28,"comment":"someone-else"}}]});
        let mut attempts = 0;
        assert_eq!(
            recover_owned(None, || {
                attempts += 1;
                if attempts == 1 {
                    return Err("temporary".into());
                }
                owned_table(&own, "rs_a", "ownership-token")
            })
            .unwrap(),
            Some(27)
        );
        assert_eq!(
            recover_owned(None, || owned_table(&other, "rs_a", "ownership-token")).unwrap(),
            None
        );
        let link = json!({"ifname":"rsx","ifindex":32,"address":"02:00:00:00:01:02","linkinfo":{"info_kind":"veth"}});
        let mut attempts = 0;
        assert_eq!(
            recover_owned(None, || {
                attempts += 1;
                if attempts == 1 {
                    return Err("temporary".into());
                }
                owned_link(std::slice::from_ref(&link), "rsx", "02:00:00:00:01:02")
            })
            .unwrap(),
            Some(32)
        );
        assert_eq!(
            recover_owned(Some(19), || owned_link(
                std::slice::from_ref(&link),
                "rsx",
                "02:00:00:00:01:02"
            ))
            .unwrap(),
            None
        );
        assert_eq!(
            recover_owned(None, || owned_link(
                std::slice::from_ref(&link),
                "rsx",
                "02:00:00:00:01:03"
            ))
            .unwrap(),
            None
        );
    }
    #[test]
    fn namespace_teardown_rediscovers_descendants_and_confirms_empty_or_reports_failure() {
        let mut batches = vec![vec![31], vec![32], vec![], vec![]].into_iter();
        let mut signals = Vec::new();
        drain_namespace(
            Duration::from_secs(1),
            Duration::ZERO,
            || Ok(batches.next().unwrap()),
            |p, s| {
                signals.push((p, s));
                Ok(())
            },
            |_| Ok(true),
        )
        .unwrap();
        assert_eq!(signals, [(31, libc::SIGTERM), (32, libc::SIGKILL)]);
        let e = drain_namespace(
            Duration::from_millis(8),
            Duration::from_millis(1),
            || Ok(vec![31]),
            |_, _| Err("signal denied".into()),
            |_| Ok(true),
        )
        .unwrap_err();
        assert!(e.contains("signal denied"));
    }

    #[test]
    fn ready_pipe_closes_while_supervisor_remains_alive() {
        use std::io::BufRead;
        const ENV: &str = "ROUTE_SWITCHER_READY_TEST";
        if std::env::var_os(ENV).is_some() {
            publish_ready(false).unwrap();
            let mut end = [0];
            let _ = io::stdin().read(&mut end);
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "helper::tests::ready_pipe_closes_while_supervisor_remains_alive",
                "--nocapture",
            ])
            .env(ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        nonblocking(&stdout).unwrap();
        let mut data = Vec::new();
        let until = Instant::now() + Duration::from_secs(2);
        let mut eof = false;
        while Instant::now() < until {
            if drain(&mut stdout, &mut data).unwrap() {
                eof = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(eof);
        let lines = data.lines().collect::<Result<Vec<_>, _>>().unwrap();
        assert!(lines.windows(2).any(|l| l == ["READY", r#"{"vpn":false}"#]));
        assert!(child.try_wait().unwrap().is_none());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn readiness_contains_actual_egress_in_one_frame() {
        assert_eq!(ready_frame(true), b"READY\n{\"vpn\":true}\n");
        assert_eq!(ready_frame(false), b"READY\n{\"vpn\":false}\n");
    }
}

use crate::{Outcome, drain, err, network::verify_ipv4_flow, nonblocking};
use ipnet::Ipv4Net;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::{CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SAFE_PATH: &str = "/usr/bin:/usr/sbin:/bin:/sbin";
const INSTALLED: &str = "/usr/local/libexec/route-switcher-netns";
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn interrupted(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn now() -> Outcome<f64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(err)?
        .as_secs_f64())
}
fn active() -> Outcome<()> {
    if STOP.load(Ordering::Relaxed) {
        Err("Routed application stopped".into())
    } else {
        Ok(())
    }
}
fn deadline(end: f64, time: f64) -> Outcome<()> {
    if !end.is_finite() || end <= time || end > time + 120. {
        return Err("Invalid or expired authorization request".into());
    }
    Ok(())
}
fn device(s: &str) -> Outcome<&str> {
    if s.is_empty()
        || s.len() > 15
        || s.starts_with('-')
        || matches!(s, "." | "..")
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err("Invalid network device".into());
    }
    Ok(s)
}
fn desktop_uid(s: &str) -> Outcome<u32> {
    let n = s.parse::<u32>().map_err(err)?;
    if !(1000..u32::MAX).contains(&n) || n == 65534 || !s.bytes().all(|c| c.is_ascii_digit()) {
        return Err("A regular desktop user is required".into());
    }
    Ok(n)
}
type Gui = BTreeMap<String, String>;
fn gui_env(s: &str) -> Outcome<Gui> {
    if s.len() > 32768 {
        return Err("Application environment too large".into());
    }
    let env: Gui = serde_json::from_str(s).map_err(err)?;
    for (k, v) in &env {
        if !matches!(
            k.as_str(),
            "DISPLAY"
                | "WAYLAND_DISPLAY"
                | "XAUTHORITY"
                | "XDG_RUNTIME_DIR"
                | "DBUS_SESSION_BUS_ADDRESS"
        ) || v.len() > 4096
            || v.chars().any(char::is_control)
        {
            return Err("Invalid application environment".into());
        }
    }
    Ok(env)
}
fn app_args(args: &[String]) -> Outcome<()> {
    if args.is_empty()
        || args.len() > 256
        || args[0].is_empty()
        || args[0].starts_with('-')
        || args.iter().any(|a| a.contains('\0') || a.len() > 32768)
        || args.iter().map(String::len).sum::<usize>() > 128 * 1024
    {
        return Err("Invalid application command".into());
    }
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EgressMode {
    Auto,
    Vpn,
    Direct,
}
struct Request {
    egress: EgressMode,
    device: String,
    gui: Gui,
    end: f64,
    argv: Vec<String>,
}
impl Request {
    fn parse(args: &[String], time: f64) -> Outcome<Self> {
        let sep = args
            .iter()
            .position(|a| a == "--")
            .ok_or("Application command needs --")?;
        let (opts, app) = args.split_at(sep);
        app_args(&app[1..])?;
        let mut values = BTreeMap::new();
        for pair in opts.chunks(2) {
            if pair.len() != 2
                || !matches!(
                    pair[0].as_str(),
                    "--device" | "--gui-env" | "--deadline" | "--egress"
                )
                || values.insert(pair[0].as_str(), pair[1].as_str()).is_some()
            {
                return Err("Invalid helper options".into());
            }
        }
        let end = values
            .get("--deadline")
            .ok_or("Missing authorization deadline")?
            .parse()
            .map_err(err)?;
        deadline(end, time)?;
        let egress = match values.get("--egress").copied() {
            None => EgressMode::Auto,
            Some("vpn") => EgressMode::Vpn,
            Some("direct") => EgressMode::Direct,
            Some(_) => return Err("Invalid egress mode".into()),
        };
        Ok(Self {
            egress,
            device: device(values.get("--device").ok_or("Missing device")?)?.into(),
            gui: gui_env(values.get("--gui-env").copied().unwrap_or("{}"))?,
            end,
            argv: app[1..].into(),
        })
    }
    fn check(&self) -> Outcome<()> {
        active()?;
        deadline(self.end, now()?)
    }
}

struct Account {
    name: String,
    home: PathBuf,
    gid: u32,
}
fn account(uid: u32) -> Outcome<Account> {
    let mut buf = vec![0u8; 65536];
    let mut pwd = std::mem::MaybeUninit::uninit();
    let mut out = std::ptr::null_mut();
    // All passwd strings are copied before the backing buffer goes out of scope.
    unsafe {
        if libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut out,
        ) != 0
            || out.is_null()
        {
            return Err("Unknown desktop user".into());
        }
        let p = pwd.assume_init();
        let name = CStr::from_ptr(p.pw_name).to_str().map_err(err)?.to_owned();
        let home = PathBuf::from(CStr::from_ptr(p.pw_dir).to_str().map_err(err)?);
        if p.pw_uid != uid
            || p.pw_gid == 0
            || name.is_empty()
            || name.starts_with('-')
            || !home.is_absolute()
        {
            return Err("Invalid user account".into());
        }
        Ok(Account {
            name,
            home,
            gid: p.pw_gid,
        })
    }
}

#[derive(Clone, Copy)]
enum Tool {
    Ip,
    Nm,
    Nft,
    Wg,
    Runuser,
    Sysctl,
    Iptables,
}
impl Tool {
    fn path(self) -> PathBuf {
        let name = match self {
            Self::Ip => "ip",
            Self::Nm => "nmcli",
            Self::Nft => "nft",
            Self::Wg => "wg",
            Self::Runuser => "runuser",
            Self::Sysctl => "sysctl",
            Self::Iptables => "iptables",
        };
        let bin = Path::new("/usr/bin").join(name);
        if bin.is_file() {
            bin
        } else {
            Path::new("/usr/sbin").join(name)
        }
    }
}
fn root_cmd(tool: Tool) -> Command {
    let mut cmd = Command::new(tool.path());
    cmd.env_clear()
        .env("PATH", SAFE_PATH)
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Keep only standard descriptors across exec, including on the runuser path.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}
fn exec(mut cmd: Command) -> Outcome<String> {
    let mut child = cmd.spawn().map_err(err)?;
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or("Missing command output")?;
        let mut stderr = child.stderr.take().ok_or("Missing command errors")?;
        nonblocking(&stdout).map_err(err)?;
        nonblocking(&stderr).map_err(err)?;
        let end = Instant::now() + Duration::from_secs(3);
        let (mut out, mut errors) = (Vec::new(), Vec::new());
        while Instant::now() < end {
            let a = drain(&mut stdout, &mut out)?;
            let b = drain(&mut stderr, &mut errors)?;
            if a && b
                && let Some(status) = child.try_wait().map_err(err)?
            {
                if !status.success() {
                    return Err(format!(
                        "{}: {}",
                        cmd.get_program().to_string_lossy(),
                        String::from_utf8_lossy(&errors[..errors.len().min(1024)]).trim()
                    ));
                }
                return String::from_utf8(out)
                    .map(|s| s.trim_end().into())
                    .map_err(err);
            }
            thread::sleep(Duration::from_millis(2));
        }
        Err("Networking command timed out".into())
    })();
    // An unreaped leader pins its process-group number.
    if child.try_wait().ok() == Some(None) {
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
    result
}
fn run(tool: Tool, args: &[&str]) -> Outcome<String> {
    let mut cmd = root_cmd(tool);
    cmd.args(args);
    exec(cmd)
}
fn ip(args: &[&str]) -> Outcome<String> {
    run(Tool::Ip, args)
}
fn rows(args: &[&str]) -> Outcome<Vec<Value>> {
    serde_json::from_str(&ip(args)?).map_err(err)
}
fn nm(field: &str, dev: &str) -> Outcome<String> {
    run(Tool::Nm, &["-g", field, "device", "show", dev])
}
fn prefix(s: &str) -> Outcome<Ipv4Net> {
    if s == "default" {
        return Ok(Ipv4Net::default());
    }
    s.parse::<Ipv4Net>()
        .map(|n| n.trunc())
        .or_else(|_| s.parse::<Ipv4Addr>().map(Ipv4Net::from))
        .map_err(err)
}
fn allocate_subnet(routes: &[Value]) -> Outcome<Ipv4Net> {
    let occupied = routes
        .iter()
        .map(|r| prefix(r["dst"].as_str().ok_or("Invalid route destination")?))
        .collect::<Outcome<Vec<_>>>()?;
    for second in 203..=206 {
        for third in 0..=255 {
            let net = Ipv4Net::new(Ipv4Addr::new(10, second, third, 0), 30).unwrap();
            if !occupied
                .iter()
                .filter(|n| n.prefix_len() > 1)
                .any(|n| n.contains(&net.network()) || net.contains(&n.network()))
            {
                return Ok(net);
            }
        }
    }
    Err("No free private subnet".into())
}

fn verified(
    dev: &str,
    endpoint: Option<Ipv4Addr>,
    forward: Option<(&str, Ipv4Addr)>,
) -> Outcome<bool> {
    verify_ipv4_flow(dev, endpoint, forward, rows)
}
fn classify(dev: &str, tunnel: bool, physical: bool, verified: bool) -> Outcome<Option<String>> {
    if !verified || !(physical || tunnel) {
        return Err("General public IPv4 egress could not be verified".into());
    }
    Ok(tunnel.then(|| dev.to_owned()))
}
fn peer_mark(peers: &str, raw: &str) -> Option<(Ipv4Addr, u32)> {
    let fields = peers.split_whitespace().collect::<Vec<_>>();
    let [_, endpoint] = fields.as_slice() else {
        return None;
    };
    let ep = endpoint.parse::<SocketAddrV4>().ok()?;
    if ep.port() == 0 {
        return None;
    }
    let mark = if let Some(hex) = raw.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        raw.parse().ok()?
    };
    if mark == 0 {
        return None;
    }
    Some((*ep.ip(), mark))
}
fn wg_endpoint(dev: &str) -> Option<Ipv4Addr> {
    let peers = run(Tool::Wg, &["show", dev, "endpoints"]).ok()?;
    let raw = run(Tool::Wg, &["show", dev, "fwmark"]).ok()?;
    let (ep, mark) = peer_mark(&peers, &raw)?;
    let route = rows(&[
        "-j",
        "-4",
        "route",
        "get",
        &ep.to_string(),
        "mark",
        &mark.to_string(),
    ])
    .ok()?;
    let [r] = route.as_slice() else {
        return None;
    };
    let out = device(r["dev"].as_str()?).ok()?;
    if r["dst"] != ep.to_string()
        || r.get("type").is_some_and(|k| k != "unicast")
        || ["nexthops", "nhid", "encap"]
            .iter()
            .any(|k| r.get(k).is_some())
    {
        return None;
    }
    (crate::network::physical(&nm("GENERAL.TYPE", out).ok()?) && physical_link(out).is_ok())
        .then_some(ep)
}
fn physical_link(name: &str) -> Outcome<()> {
    if !Path::new("/sys/class/net")
        .join(device(name)?)
        .join("device")
        .exists()
    {
        return Err("Select a hardware Ethernet or Wi-Fi interface".into());
    }
    Ok(())
}
#[derive(Debug, PartialEq)]
struct Egress {
    vpn: Option<String>,
    index: u32,
}
// iproute2's XFRM policy printer uses selectors at column zero and indented
// details. Unknown record shapes fail closed. Only IPv4 policies are requested.
fn direct_xfrm(list: Outcome<String>) -> Outcome<()> {
    let raw = list?;
    let mut dst = None;
    let mut direction = false;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let mut words = line.split_whitespace();
        let kind = words.next().ok_or("Malformed XFRM policy")?;
        if !line.starts_with(char::is_whitespace) {
            if dst.is_some() && !direction {
                return Err("Missing XFRM policy direction".into());
            }
            if kind != "src" {
                return Err("Unknown XFRM policy selector".into());
            }
            let _src = prefix(words.next().ok_or("Missing XFRM source")?)?;
            if words.next() != Some("dst") {
                return Err("Invalid XFRM destination selector".into());
            }
            dst = Some(prefix(words.next().ok_or("Missing XFRM destination")?)?);
            direction = false;
        } else {
            let target = dst.ok_or("XFRM policy without selector")?;
            if kind != "dir" {
                // Template/transform attributes constrain this selector. A new
                // record format cannot silently inherit a previous private prefix.
                if direction && matches!(kind, "tmpl" | "proto" | "mark" | "if_id") {
                    continue;
                }
                return Err("Unknown XFRM policy detail".into());
            }
            if direction {
                return Err("Duplicate XFRM direction".into());
            }
            direction = true;
            match words.next() {
                Some("in") => (),
                Some("out" | "fwd") => {
                    if ![
                        "10.0.0.0/8",
                        "172.16.0.0/12",
                        "192.168.0.0/16",
                        "100.64.0.0/10",
                        "169.254.0.0/16",
                        "127.0.0.0/8",
                    ]
                    .iter()
                    .any(|net| net.parse::<Ipv4Net>().unwrap().contains(&target))
                    {
                        return Err(
                            "Direct IPv4 routing cannot be verified with a public XFRM policy"
                                .into(),
                        );
                    }
                }
                _ => return Err("Unknown XFRM policy direction".into()),
            }
        }
    }
    if dst.is_some() && !direction {
        return Err("Missing XFRM policy direction".into());
    }
    Ok(())
}
fn host_egress() -> Outcome<Egress> {
    let route = rows(&["-j", "-4", "route", "get", "1.1.1.1"])?;
    let [r] = route.as_slice() else {
        return Err("Ambiguous IPv4 route".into());
    };
    let candidate = device(r["dev"].as_str().ok_or("No internet route")?)?;
    let links = rows(&["-j", "-d", "link", "show", "dev", candidate])?;
    let [link] = links.as_slice() else {
        return Err("Egress link missing".into());
    };
    let kind = link["linkinfo"]["info_kind"].as_str().unwrap_or("");
    let nm_kind = nm("GENERAL.TYPE", candidate).unwrap_or_default();
    let phys = crate::network::physical(&nm_kind) && physical_link(candidate).is_ok();
    let tunnel = crate::network::tunnel(kind) || crate::network::tunnel(&nm_kind);
    let endpoint = if kind == "wireguard" {
        wg_endpoint(candidate)
    } else {
        None
    };
    let vpn = classify(
        candidate,
        tunnel,
        phys,
        verified(candidate, endpoint, None)?,
    )?;
    if vpn.is_none() {
        direct_xfrm(ip(&["-4", "xfrm", "policy", "list"]))?;
    }
    Ok(Egress {
        vpn,
        index: index(link)?,
    })
}
fn index(link: &Value) -> Outcome<u32> {
    link["ifindex"]
        .as_u64()
        .and_then(|i| u32::try_from(i).ok())
        .filter(|i| *i > 0)
        .ok_or("Invalid interface index".into())
}
fn link_index(name: &str) -> Outcome<u32> {
    let links = rows(&["-j", "link", "show", "dev", name])?;
    let [link] = links.as_slice() else {
        return Err("Interface disappeared".into());
    };
    index(link)
}

fn allocation_lock(request: &Request) -> Outcome<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/run/route-switcher.lock")
        .map_err(err)?;
    let m = file.metadata().map_err(err)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 || m.nlink() != 1 {
        return Err("Unsafe allocation lock".into());
    }
    loop {
        request.check()?;
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(err(e)),
        }
    }
}
fn regular_dir(path: &Path) -> Outcome<()> {
    let m = fs::symlink_metadata(path).map_err(err)?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
        return Err("Untrusted system directory".into());
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Identity(u64, u64);
fn identity(path: &Path) -> Outcome<Identity> {
    let m = fs::metadata(path).map_err(err)?;
    Ok(Identity(m.dev(), m.ino()))
}

// A successful create owns a name even if opening it or reading its first
// identity fails. Keep the original descriptor across cleanup and never
// acquire a later path occupant as the owner after a pin failure.
struct CreatedObject {
    path: PathBuf,
    directory: bool,
    pin: Option<File>,
}
impl CreatedObject {
    fn pin<'a>(slot: &'a mut Option<Self>, path: &Path, directory: bool) -> Outcome<&'a Self> {
        let created = slot.insert(Self {
            path: path.into(),
            directory,
            pin: None,
        });
        let flags =
            libc::O_NOFOLLOW | libc::O_NONBLOCK | if directory { libc::O_DIRECTORY } else { 0 };
        created.pin = Some(
            OpenOptions::new()
                .read(true)
                .custom_flags(flags)
                .open(path)
                .map_err(|e| created.retained(e))?,
        );
        Ok(created)
    }
    fn retained(&self, detail: impl std::fmt::Display) -> String {
        format!("Retained {}: {detail}", self.path.display())
    }
    fn verify(&self) -> Outcome<Identity> {
        self.verify_with(File::metadata)
    }
    fn verify_with(
        &self,
        mut inspect: impl FnMut(&File) -> io::Result<fs::Metadata>,
    ) -> Outcome<Identity> {
        let pin = self
            .pin
            .as_ref()
            .ok_or_else(|| self.retained("original object could not be pinned"))?;
        recover_owned(None, || {
            let pinned = inspect(pin).map_err(err)?;
            let named = fs::symlink_metadata(&self.path).map_err(err)?;
            let id = Identity(pinned.dev(), pinned.ino());
            let expected_type = if self.directory {
                pinned.is_dir()
            } else {
                pinned.is_file()
            };
            Ok((expected_type && Identity(named.dev(), named.ino()) == id).then_some(id))
        })
        .map_err(|e| self.retained(e))?
        .ok_or_else(|| self.retained("object identity changed"))
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
struct ResolverMounts {
    nss: Identity,
    dns: Identity,
}
impl ResolverMounts {
    fn verify(&self, etc: &Path) -> Outcome<()> {
        if identity(&etc.join("nsswitch.conf"))? != self.nss
            || identity(&etc.join("resolv.conf"))? != self.dns
        {
            return Err(
                "Application resolver mounts do not match the session configuration".into(),
            );
        }
        Ok(())
    }
}
fn nss_config(host: &str) -> String {
    let mut result = String::new();
    for line in host.split_inclusive('\n') {
        // glibc reads physical lines and accepts either ':' or whitespace after the database.
        let database = line
            .trim_start()
            .split(|c: char| c == ':' || c.is_ascii_whitespace())
            .next();
        if !database.is_some_and(|db| db.eq_ignore_ascii_case("hosts")) {
            result.push_str(line);
        }
    }
    if !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    result.push_str("hosts: files dns\n");
    result
}
struct Route {
    table: String,
    spec: Vec<String>,
}
impl Route {
    fn new(table: &str, spec: &[&str]) -> Self {
        Self {
            table: table.into(),
            spec: spec.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn command<'a>(&'a self, action: &'a str) -> Vec<&'a str> {
        let mut a = vec!["-4", "route", action, "table", &self.table];
        a.extend(self.spec.iter().map(String::as_str));
        a
    }
}

fn firewall(
    table: &str,
    owner: &str,
    host: u32,
    physical: u32,
    egress: u32,
    app: Ipv4Addr,
    lan: &[Ipv4Net],
) -> String {
    use std::fmt::Write as _;
    let mut script = format!(
        "create table inet {table} {{ comment \"{owner}\"; }}\nadd chain inet {table} nat {{ type nat hook postrouting priority srcnat; policy accept; }}\nadd chain inet {table} forward {{ type filter hook forward priority -10; policy accept; }}\n"
    );
    if physical != egress {
        for subnet in lan {
            writeln!(
                script,
                "add rule inet {table} forward iif {host} ip daddr {subnet} oif != {physical} drop"
            )
            .unwrap();
        }
    }
    let mut permit = |output: u32, dst: String| {
        writeln!(
            script,
            "add rule inet {table} nat iif {host} ip saddr {app} {dst}oif {output} masquerade"
        )
        .unwrap();
        writeln!(
            script,
            "add rule inet {table} forward iif {host} ip saddr {app} {dst}oif {output} accept"
        )
        .unwrap();
    };
    permit(egress, String::new());
    if physical != egress {
        for subnet in lan {
            permit(physical, format!("ip daddr {subnet} "));
        }
    }
    for output in std::collections::BTreeSet::from([physical, egress]) {
        writeln!(script,"add rule inet {table} forward iif {output} oif {host} ip daddr {app} ct state established,related accept").unwrap();
    }
    writeln!(script, "add rule inet {table} forward iif {host} drop").unwrap();
    writeln!(script, "add rule inet {table} forward oif {host} drop").unwrap();
    script
}
fn forward_exceptions(
    host: &str,
    tag: &str,
    app: Ipv4Addr,
    outputs: &std::collections::BTreeSet<&str>,
) -> Vec<Vec<String>> {
    let app = format!("{app}/32");
    let comment = format!("route-switcher:{tag}");
    let spec = |args: &[&str]| {
        args.iter()
            .copied()
            .chain(["-m", "comment", "--comment", &comment, "-j", "ACCEPT"])
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let mut specs = Vec::new();
    for out in outputs {
        specs.push(spec(&["-i", host, "-o", out, "-s", &app]));
        specs.push(spec(&[
            "-i",
            out,
            "-o",
            host,
            "-d",
            &app,
            "-m",
            "conntrack",
            "--ctstate",
            "RELATED,ESTABLISHED",
        ]));
    }
    specs
}
fn iptables_forward(action: &[&str], spec: &[String]) -> Outcome<String> {
    let mut args = vec!["-w", "2"];
    args.extend_from_slice(action);
    args.extend(spec.iter().map(String::as_str));
    run(Tool::Iptables, &args)
}
fn table_handle(doc: &Value, name: &str) -> Outcome<u64> {
    let entries = doc["nftables"].as_array().ok_or("Malformed nft listing")?;
    entries
        .iter()
        .filter_map(|e| e.get("table"))
        .find(|t| t["name"] == name && t["family"] == "inet")
        .and_then(|t| t["handle"].as_u64())
        .filter(|h| *h > 0)
        .ok_or("Missing nft table handle".into())
}
fn owned_table(doc: &Value, name: &str, owner: &str) -> Outcome<Option<u64>> {
    let handle = table_handle(doc, name)?;
    let table = doc["nftables"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("table"))
        .find(|t| t["name"] == name && t["family"] == "inet")
        .unwrap();
    Ok((table["comment"] == owner).then_some(handle))
}
fn owned_link(links: &[Value], name: &str, mac: &str) -> Outcome<Option<u32>> {
    let [link] = links else {
        return Err("Ambiguous veth inspection".into());
    };
    if link["ifname"] != name {
        return Err("Unexpected veth name".into());
    }
    let id = index(link)?;
    Ok((link["linkinfo"]["info_kind"] == "veth" && link["address"] == mac).then_some(id))
}
fn recover_owned<T: Copy + Eq>(
    saved: Option<T>,
    mut inspect: impl FnMut() -> Outcome<Option<T>>,
) -> Outcome<Option<T>> {
    let mut error = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(15));
        }
        match inspect() {
            Ok(id) => return Ok(id.filter(|v| saved.is_none_or(|old| *v == old))),
            Err(e) => error = e,
        }
    }
    Err(error)
}
fn inspect_firewall(table: &str) -> Outcome<Value> {
    let raw = run(Tool::Nft, &["-j", "-a", "list", "table", "inet", table])?;
    serde_json::from_str(&raw).map_err(err)
}
fn plan_routes(
    table: &str,
    physical: &str,
    vpn: Option<&str>,
    gateway: Option<Ipv4Addr>,
    lan: &[Ipv4Net],
) -> Outcome<Vec<Route>> {
    let mut routes = vec![Route::new(
        table,
        &["unreachable", "default", "metric", "32760"],
    )];
    if let Some(tun) = vpn {
        routes.push(Route::new(table, &["default", "dev", tun, "metric", "10"]));
    } else {
        let gw = gateway.ok_or("Missing physical gateway")?.to_string();
        routes.push(Route::new(
            table,
            &[
                "default", "via", &gw, "dev", physical, "onlink", "metric", "10",
            ],
        ));
    }
    for subnet in lan {
        routes.push(Route::new(
            table,
            &[&subnet.to_string(), "dev", physical, "scope", "link"],
        ));
    }
    Ok(routes)
}
fn install_firewall(script: &str) -> Outcome<()> {
    // Atomic nft batch from an anonymous regular file. A full input pipe cannot stall supervision.
    let fd = unsafe { libc::memfd_create(c"route-switcher-nft".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(err(io::Error::last_os_error()));
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(script.as_bytes()).map_err(err)?;
    file.rewind().map_err(err)?;
    let mut cmd = root_cmd(Tool::Nft);
    cmd.args(["-f", "-"]).stdin(file);
    exec(cmd).map(|_| ())
}
fn connected_lan(dev: &str, routes: &[Value], addrs: &[Value]) -> Outcome<Vec<Ipv4Net>> {
    let [link] = addrs else {
        return Err("Ambiguous physical interface addresses".into());
    };
    if link["ifname"] != dev {
        return Err("Physical interface address mismatch".into());
    }
    let mut networks = Vec::new();
    for a in link["addr_info"]
        .as_array()
        .ok_or("Missing physical interface addresses")?
    {
        if a["family"] != "inet" || a["scope"] == "host" {
            continue;
        }
        let address = a["local"]
            .as_str()
            .ok_or("Missing adapter IPv4 address")?
            .parse()
            .map_err(err)?;
        let len = a["prefixlen"]
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or("Invalid adapter prefix")?;
        let net = Ipv4Net::new(address, len).map_err(err)?.trunc();
        if len > 0 {
            networks.push(net);
        }
    }
    let mut lan = Vec::new();
    for r in routes {
        if r["dev"] != dev
            || r["scope"] != "link"
            || r.get("gateway").is_some()
            || ["nexthops", "nhid", "encap"]
                .iter()
                .any(|k| r.get(k).is_some())
            || r.get("type").is_some_and(|t| t != "unicast")
        {
            continue;
        }
        let net = prefix(r["dst"].as_str().ok_or("Missing local route destination")?)?;
        if networks.iter().any(|n| n.contains(&net)) && !lan.contains(&net) {
            lan.push(net);
        }
    }
    if lan.len() > 128 {
        return Err("Too many connected routes".into());
    }
    lan.sort_unstable();
    Ok(lan)
}
fn verify_lan(dev: &str, expected: &[Ipv4Net], routes: &[Value], addrs: &[Value]) -> Outcome<()> {
    if connected_lan(dev, routes, addrs)? != expected {
        return Err("Physical LAN prefixes changed".into());
    }
    Ok(())
}
struct Network {
    host: Egress,
    direct: bool,
    physical: u32,
    egress: String,
    egress_index: u32,
    gateway: Option<Ipv4Addr>,
    lan: Vec<Ipv4Net>,
    dns: Vec<Ipv4Addr>,
}
impl Network {
    /// Tunnel the app traffic is forced through, if any.
    fn tunnel(&self) -> Option<&str> {
        if self.direct {
            None
        } else {
            self.host.vpn.as_deref()
        }
    }
    fn read(physical: &str, mode: EgressMode) -> Outcome<Self> {
        if fs::read_to_string("/proc/sys/net/ipv4/ip_forward")
            .map_err(err)?
            .trim()
            != "1"
        {
            return Err("Enable IPv4 forwarding in system settings first".into());
        }
        physical_link(physical)?;
        if !crate::network::physical(&nm("GENERAL.TYPE", physical)?)
            || nm("GENERAL.STATE", physical)?.split_whitespace().next() != Some("100")
        {
            return Err("The physical connection is not connected".into());
        }
        let host = host_egress()?;
        if mode == EgressMode::Vpn && host.vpn.is_none() {
            return Err("No verified VPN is active, so this app was not started".into());
        }
        let direct = mode == EgressMode::Direct;
        let tunnel = if direct { None } else { host.vpn.clone() };
        let egress = tunnel.unwrap_or_else(|| physical.into());
        let egress_index = link_index(&egress)?;
        let physical_index = link_index(physical)?;
        for output in std::collections::BTreeSet::from([egress.as_str(), physical]) {
            let mut max = 0;
            for iface in ["all", output] {
                let s = fs::read_to_string(
                    Path::new("/proc/sys/net/ipv4/conf")
                        .join(iface)
                        .join("rp_filter"),
                )
                .map_err(err)?;
                let v = s.trim().parse::<u8>().map_err(err)?;
                if v > 2 {
                    return Err("Invalid reverse path filter setting".into());
                }
                max = max.max(v);
            }
            if max == 1 {
                return Err("Strict reverse-path filtering prevents per-app routing".into());
            }
        }
        let routes = rows(&["-j", "-4", "route", "show", "table", "main"])?;
        let gateway = routes
            .iter()
            .filter(|r| r["dev"] == physical && r["dst"] == "default")
            .find_map(|r| r["gateway"].as_str())
            .map(str::parse::<Ipv4Addr>)
            .transpose()
            .map_err(err)?;
        if (direct || host.vpn.is_none()) && gateway.is_none() {
            return Err("No IPv4 gateway on the selected interface".into());
        }
        let addrs = rows(&["-j", "-4", "address", "show", "dev", physical])?;
        let lan = connected_lan(physical, &routes, &addrs)?;
        let mut dns = Vec::new();
        for line in nm("IP4.DNS", &egress)?.lines().filter(|s| !s.is_empty()) {
            let addr = line.parse::<Ipv4Addr>().map_err(err)?;
            if !(addr.is_loopback()
                || addr.is_unspecified()
                || addr.is_multicast()
                || addr.is_broadcast())
            {
                dns.push(addr);
            }
        }
        if dns.is_empty() || dns.len() > 32 {
            return Err("No usable IPv4 DNS configuration".into());
        }
        Ok(Self {
            host,
            direct,
            physical: physical_index,
            egress,
            egress_index,
            gateway,
            lan,
            dns,
        })
    }
}
fn nonce() -> Outcome<(String, String)> {
    let mut b = [0u8; 12];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(err)?;
    let token = b[..6]
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect::<String>();
    let num = 30000 + u32::from_ne_bytes(b[8..].try_into().unwrap()) % 20000;
    Ok((token, num.to_string()))
}
fn table_free(table: &str) -> Outcome<()> {
    if !ip(&["-4", "rule", "show", "table", table])?.is_empty() {
        return Err("Routing table is in use".into());
    }
    match ip(&["-4", "route", "show", "table", table]) {
        Ok(s) if s.is_empty() => Ok(()),
        Err(e) if e.contains("FIB table does not exist") => Ok(()),
        Ok(_) => Err("Routing table is in use".into()),
        Err(e) => Err(e),
    }
}
struct Session {
    ns: String,
    host: String,
    peer: String,
    table: String,
    nft: String,
    owner: String,
    mac: String,
    conf: PathBuf,
    namespace: Option<CreatedObject>,
    veth: Option<u32>,
    created_veth: bool,
    firewall: bool,
    firewall_listing: Option<Value>,
    forward: Vec<Vec<String>>,
    rule: bool,
    routes: Vec<Route>,
    config: Option<CreatedObject>,
    resolv: bool,
    nss: bool,
    mounts: Option<ResolverMounts>,
    child: Option<Child>,
}
impl Session {
    fn new() -> Outcome<Self> {
        let (token, table) = nonce()?;
        let ns = format!("rs-{token}");
        let mut bytes = [0u8; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(err)?;
        let owner = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mac = format!(
            "02:{}",
            bytes[..5]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(":")
        );
        Ok(Self {
            conf: Path::new("/etc/netns").join(&ns),
            ns,
            host: format!("rs{token}"),
            peer: format!("rp{token}"),
            nft: format!("rs_{token}"),
            owner,
            mac,
            table,
            namespace: None,
            veth: None,
            created_veth: false,
            firewall: false,
            firewall_listing: None,
            forward: Vec::new(),
            rule: false,
            routes: Vec::new(),
            config: None,
            resolv: false,
            nss: false,
            mounts: None,
            child: None,
        })
    }
    fn namespace_path(&self) -> PathBuf {
        Path::new("/run/netns").join(&self.ns)
    }
    fn inspect_veth(&self) -> Outcome<Option<u32>> {
        let links = rows(&["-j", "-d", "link", "show", "dev", &self.host])?;
        owned_link(&links, &self.host, &self.mac)
    }
    fn rule(&self, action: &str) -> Outcome<String> {
        ip(&[
            "-4",
            "rule",
            action,
            "priority",
            "90",
            "iif",
            &self.host,
            "lookup",
            &self.table,
        ])
    }
    fn configure(&mut self, req: &Request, net: &Network, subnet: Ipv4Net) -> Outcome<Ipv4Addr> {
        req.check()?;
        table_free(&self.table)?;
        let etc = Path::new("/etc/netns");
        match fs::create_dir(etc) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(err(e)),
        }
        regular_dir(etc)?;
        fs::create_dir(&self.conf).map_err(err)?;
        CreatedObject::pin(&mut self.config, &self.conf, true)?.verify()?;
        let mut resolv = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(self.conf.join("resolv.conf"))
            .map_err(err)?;
        self.resolv = true;
        for server in &net.dns {
            writeln!(resolv, "nameserver {server}").map_err(err)?;
        }
        let mut host_nss = String::new();
        File::open("/etc/nsswitch.conf")
            .map_err(err)?
            .take(65537)
            .read_to_string(&mut host_nss)
            .map_err(err)?;
        if host_nss.len() > 65536 {
            return Err("NSS configuration too large".into());
        }
        let mut nss = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(self.conf.join("nsswitch.conf"))
            .map_err(err)?;
        self.nss = true;
        nss.write_all(nss_config(&host_nss).as_bytes())
            .map_err(err)?;
        let dnsm = resolv.metadata().map_err(err)?;
        let nssm = nss.metadata().map_err(err)?;
        self.mounts = Some(ResolverMounts {
            nss: Identity(nssm.dev(), nssm.ino()),
            dns: Identity(dnsm.dev(), dnsm.ino()),
        });
        drop(nss);
        drop(resolv);
        ip(&["netns", "add", &self.ns])?;
        let ns_path = self.namespace_path();
        CreatedObject::pin(&mut self.namespace, &ns_path, false)?.verify()?;
        let base = u32::from(subnet.network());
        let gateway = Ipv4Addr::from(base + 1).to_string();
        let app = Ipv4Addr::from(base + 2);
        ip(&[
            "link", "add", "name", &self.host, "address", &self.mac, "type", "veth", "peer",
            "name", &self.peer,
        ])?;
        self.created_veth = true;
        self.veth = Some(
            self.inspect_veth()?
                .ok_or("Created veth identity mismatch")?,
        );
        ip(&["link", "set", &self.peer, "netns", &self.ns])?;
        ip(&[
            "netns",
            "exec",
            &self.ns,
            Tool::Sysctl.path().to_str().ok_or("Invalid sysctl path")?,
            "-q",
            "-w",
            "net.ipv6.conf.default.disable_ipv6=1",
            "net.ipv6.conf.all.disable_ipv6=1",
        ])?;
        ip(&["addr", "add", &format!("{gateway}/30"), "dev", &self.host])?;
        ip(&[
            "-n",
            &self.ns,
            "addr",
            "add",
            &format!("{app}/30"),
            "dev",
            &self.peer,
        ])?;
        ip(&["link", "set", &self.host, "up"])?;
        ip(&["-n", &self.ns, "link", "set", "lo", "up"])?;
        ip(&["-n", &self.ns, "link", "set", &self.peer, "up"])?;
        ip(&["-n", &self.ns, "route", "add", "default", "via", &gateway])?;
        for route in plan_routes(
            &self.table,
            &req.device,
            net.tunnel(),
            net.gateway,
            &net.lan,
        )? {
            ip(&route.command("add"))?;
            self.routes.push(route);
        }
        let script = firewall(
            &self.nft,
            &self.owner,
            self.veth.unwrap(),
            net.physical,
            net.egress_index,
            app,
            &net.lan,
        );
        install_firewall(&script)?;
        self.firewall = true;
        let listing = inspect_firewall(&self.nft)?;
        owned_table(&listing, &self.nft, &self.owner)?
            .ok_or("Created firewall identity mismatch")?;
        self.firewall_listing = Some(listing);
        if Tool::Iptables.path().is_file() {
            let outputs =
                std::collections::BTreeSet::from([req.device.as_str(), net.egress.as_str()]);
            for spec in forward_exceptions(&self.host, &self.nft, app, &outputs) {
                // Recorded first: cleanup checks with -C before deleting.
                self.forward.push(spec.clone());
                iptables_forward(&["-I", "FORWARD", "1"], &spec)?;
            }
        }
        self.rule("add")?;
        self.rule = true;
        req.check()?;
        Ok(app)
    }
    fn verify(&self, req: &Request, n: &Network, app: Ipv4Addr) -> Outcome<()> {
        let routes = rows(&["-j", "-4", "route", "show", "table", "main"])?;
        let addrs = rows(&["-j", "-4", "address", "show", "dev", &req.device])?;
        verify_lan(&req.device, &n.lan, &routes, &addrs)?;
        if self.firewall_listing.as_ref() != Some(&inspect_firewall(&self.nft)?)
            || host_egress()? != n.host
            || link_index(&req.device)? != n.physical
            || link_index(&n.egress)? != n.egress_index
            || !verified(&n.egress, None, Some((&self.host, app)))?
        {
            return Err("IPv4 routing changed or namespace egress is unverified".into());
        }
        for spec in &self.forward {
            iptables_forward(&["-C", "FORWARD"], spec).map_err(|_| {
                "Firewall forwarding exception was removed; relaunch the app".to_string()
            })?;
        }
        Ok(())
    }
}
fn start_ticks(pid: u32) -> Outcome<u64> {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .map_err(err)?
        .rsplit_once(')')
        .and_then(|(_, fields)| fields.split_whitespace().nth(19))
        .ok_or("Malformed process identity".into())
        .and_then(|n| n.parse().map_err(err))
}
fn pidfd(pid: u32) -> Outcome<OwnedFd> {
    let p = i32::try_from(pid).map_err(err)?;
    if p <= 1 {
        return Err("Invalid namespace process".into());
    }
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, p, 0) };
    if fd < 0 {
        return Err(err(io::Error::last_os_error()));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}
fn namespace_process(pid: u32, namespace: Identity, ticks: Option<u64>) -> Option<OwnedFd> {
    let fd = pidfd(pid).ok()?;
    // Pin first. If the task exits/reuses the numeric PID, the pidfd still refers only
    // to the old process and signaling it fails harmlessly.
    if identity(Path::new(&format!("/proc/{pid}/ns/net"))).ok() != Some(namespace)
        || ticks.is_some_and(|t| start_ticks(pid).ok() != Some(t))
    {
        return None;
    }
    Some(fd)
}
fn signal_process(fd: &OwnedFd, signal: i32) -> Outcome<()> {
    let ret = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if ret < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(err(error));
        }
    }
    Ok(())
}
fn drain_namespace(
    limit: Duration,
    interval: Duration,
    mut enumerate: impl FnMut() -> Outcome<Vec<u32>>,
    mut send: impl FnMut(u32, i32) -> Outcome<()>,
    mut stop_group: impl FnMut(i32) -> Outcome<bool>,
) -> Outcome<()> {
    let end = Instant::now() + limit;
    let mut signal = libc::SIGTERM;
    let mut empty = 0;
    let mut last_error = String::from("namespace tasks still present");
    while Instant::now() < end {
        let group_gone = match stop_group(signal) {
            Ok(done) => done,
            Err(e) => {
                last_error = e;
                false
            }
        };
        match enumerate() {
            Ok(tasks) if tasks.is_empty() && group_gone => {
                empty += 1;
                if empty == 2 {
                    return Ok(());
                }
            }
            Ok(tasks) => {
                empty = 0;
                for pid in tasks {
                    if Instant::now() >= end {
                        break;
                    }
                    if let Err(e) = send(pid, signal) {
                        last_error = e;
                    }
                }
            }
            Err(e) => {
                empty = 0;
                last_error = e;
            }
        }
        signal = libc::SIGKILL;
        thread::sleep(interval.min(end.saturating_duration_since(Instant::now())));
    }
    Err(format!(
        "Could not confirm an empty namespace: {last_error}"
    ))
}
fn user_ids(uid: u32, gid: u32) -> Outcome<()> {
    let (mut r, mut e, mut s) = (0, 0, 0);
    // runuser must already have dropped every privileged ID before this path touches
    // the desktop user's environment, home, executable or arguments.
    unsafe {
        if libc::getresuid(&mut r, &mut e, &mut s) != 0
            || [r, e, s] != [uid; 3]
            || libc::getresgid(&mut r, &mut e, &mut s) != 0
            || [r, e, s] != [gid; 3]
        {
            return Err("Application credentials were not permanently dropped".into());
        }
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(err(io::Error::last_os_error()));
        }
    }
    let status = fs::read_to_string("/proc/self/status").map_err(err)?;
    for key in ["CapPrm:", "CapEff:", "CapAmb:"] {
        let v = status
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .ok_or("Cannot verify capabilities")?;
        if u64::from_str_radix(v.trim(), 16).map_err(err)? != 0 {
            return Err("Application retained privileges".into());
        }
    }
    Ok(())
}
fn user_stage(args: &[String]) -> Outcome<()> {
    if unsafe { libc::geteuid() } == 0 || args.len() < 5 || args[3] != "--" {
        return Err("Invalid application launch stage".into());
    }
    let uid = desktop_uid(&args[0])?;
    let user = account(uid)?;
    user_ids(uid, user.gid)?;
    let gui = gui_env(&args[1])?;
    let mounts: ResolverMounts = serde_json::from_str(&args[2]).map_err(err)?;
    mounts.verify(Path::new("/etc"))?;
    // glibc may consult nscd's shared host cache ahead of the NSS hosts rule.
    // Refuse the session if a host nscd endpoint remains visible.
    if Path::new("/var/run/nscd/socket")
        .try_exists()
        .map_err(err)?
    {
        return Err("The host nscd socket is visible in the application mount namespace".into());
    }
    let argv = &args[4..];
    app_args(argv)?;
    let mut app = Command::new(&argv[0]);
    app.args(&argv[1..])
        .current_dir(&user.home)
        .env_clear()
        .env("PATH", SAFE_PATH)
        .env("HOME", &user.home)
        .env("USER", &user.name)
        .env("LOGNAME", &user.name)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{uid}/bus"),
        )
        .envs(gui)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = app.spawn().map_err(err)?; // Rust's exec-error pipe confirms actual exec.
    let pid = child.id();
    let ticks = start_ticks(pid)?;
    writeln!(io::stdout().lock(), "START {pid} {ticks}").map_err(err)?;
    child.wait().map_err(err)?;
    Ok(())
}
impl Session {
    fn launch(&mut self, req: &Request, uid: u32, user: &Account) -> Outcome<(u32, u64)> {
        let mut cmd = root_cmd(Tool::Ip);
        cmd.args(["netns", "exec", &self.ns])
            .arg(Tool::Runuser.path())
            .args([
                "-u",
                &user.name,
                "--",
                INSTALLED,
                "--user-exec",
                &uid.to_string(),
                &serde_json::to_string(&req.gui).map_err(err)?,
                &serde_json::to_string(
                    self.mounts
                        .as_ref()
                        .ok_or("Missing session resolver identities")?,
                )
                .map_err(err)?,
                "--",
            ])
            .args(&req.argv)
            .stderr(Stdio::inherit());
        self.child = Some(cmd.spawn().map_err(err)?);
        let child = self.child.as_mut().unwrap();
        let mut stdout = child
            .stdout
            .take()
            .ok_or("Missing application launch channel")?;
        nonblocking(&stdout).map_err(err)?;
        let mut buf = Vec::new();
        loop {
            req.check()?;
            let ended = drain(&mut stdout, &mut buf)?;
            if buf.len() > 100 {
                return Err("Invalid application launch handshake".into());
            }
            if buf.ends_with(b"\n") {
                let line = std::str::from_utf8(&buf)
                    .map_err(err)?
                    .trim_end_matches('\n');
                let words = line.split(' ').collect::<Vec<_>>();
                let ["START", pid, ticks] = words.as_slice() else {
                    return Err("Invalid launch acknowledgment".into());
                };
                return Ok((pid.parse().map_err(err)?, ticks.parse().map_err(err)?));
            }
            if ended || child.try_wait().map_err(err)?.is_some() {
                return Err("Application exited before startup".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn pids(&self) -> Outcome<Vec<u32>> {
        self.namespace
            .as_ref()
            .ok_or("Missing namespace identity")?
            .verify()?;
        let raw = ip(&["netns", "pids", &self.ns])?;
        raw.lines().map(|n| n.parse::<u32>().map_err(err)).collect()
    }
    fn terminate(&mut self) -> Outcome<()> {
        let Some(created) = &self.namespace else {
            return Ok(());
        };
        let ns = created.verify()?;
        let mut leader = self.child.take();
        let result = drain_namespace(
            Duration::from_secs(2),
            Duration::from_millis(50),
            || self.pids(),
            |pid, signal| {
                let fd = namespace_process(pid, ns, None)
                    .ok_or("Could not pin a listed namespace process")?;
                signal_process(&fd, signal)
            },
            |signal| {
                if let Some(child) = leader.as_mut()
                    && child.try_wait().map_err(err)?.is_none()
                {
                    // A direct, unreaped child pins its group ID; the child started a new session.
                    if unsafe { libc::kill(-(child.id() as i32), signal) } < 0 {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() != Some(libc::ESRCH) {
                            return Err(err(error));
                        }
                    }
                    return Ok(false);
                }
                Ok(true)
            },
        );
        if let Some(mut child) = leader {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        result
    }
    fn isolate_created_veth(
        &self,
        inspected: Outcome<Option<u32>>,
        errors: &mut Vec<String>,
    ) -> bool {
        match inspected {
            Ok(Some(_)) => {
                let down = ip(&["link", "set", &self.host, "down"]).is_ok();
                match ip(&["link", "del", &self.host]) {
                    Ok(_) => true,
                    Err(e) => {
                        errors.push(e);
                        down
                    }
                }
            }
            // A changed MAC, a reused name, or a rename can leave the original ifindex
            // forwarding. Only a successful operation on our own link proves isolation.
            Ok(None) => false,
            Err(e) => {
                errors.push(e);
                false
            }
        }
    }
    fn cleanup(&mut self) -> Outcome<()> {
        let mut errors = Vec::new();
        for spec in &self.forward {
            if iptables_forward(&["-C", "FORWARD"], spec).is_ok()
                && let Err(e) = iptables_forward(&["-D", "FORWARD"], spec)
            {
                errors.push(e);
            }
        }
        let isolated = !self.created_veth
            || self.isolate_created_veth(
                recover_owned(self.veth, || self.inspect_veth()),
                &mut errors,
            );
        let empty = match self.terminate() {
            Ok(()) => true,
            Err(e) => {
                errors.push(format!("Retained namespace {} for recovery. {e}", self.ns));
                false
            }
        };
        let mut record = |r: Outcome<String>| {
            if let Err(e) = r {
                errors.push(e);
            }
        };
        let decision = cleanup_decision(isolated, empty);
        if decision.remove_protection {
            if self.rule {
                record(self.rule("del"));
            }
            for route in self.routes.iter().rev() {
                // Deleting an output interface can implicitly remove routes pointing to it.
                record(ip(&route.command("del")));
            }
            if self.firewall {
                let saved = self
                    .firewall_listing
                    .as_ref()
                    .and_then(|doc| table_handle(doc, &self.nft).ok());
                let result = recover_owned(saved, || {
                    owned_table(&inspect_firewall(&self.nft)?, &self.nft, &self.owner)
                });
                match result {
                    Ok(Some(handle)) => record(run(
                        Tool::Nft,
                        &["delete", "table", "inet", "handle", &handle.to_string()],
                    )),
                    Ok(None) => (), // A new owner's table must survive cleanup.
                    Err(e) => record(Err(format!(
                        "Could not identify created nft table {}: {e}",
                        self.nft
                    ))),
                }
            }
        } else {
            errors.push(format!("Retained forwarding protection for namespace {}, ingress {}, route table {} and nft table {}",self.ns,self.host,self.table,self.nft));
        }
        if decision.remove_namespace
            && let Some(namespace) = &self.namespace
            && let Err(e) = namespace
                .verify()
                .and_then(|_| ip(&["netns", "del", &self.ns]).map_err(|e| namespace.retained(e)))
        {
            errors.push(e);
        }
        if let Some(config) = &self.config {
            if !decision.remove_namespace {
                errors.push(config.retained("namespace tasks could not be cleared"));
            } else if let Err(e) = config.verify() {
                errors.push(e);
            } else {
                for (owned, name) in [(self.nss, "nsswitch.conf"), (self.resolv, "resolv.conf")] {
                    if owned && let Err(e) = fs::remove_file(self.conf.join(name)) {
                        errors.push(config.retained(format!("{name}: {e}")));
                    }
                }
                if let Err(e) = fs::remove_dir(&self.conf) {
                    errors.push(config.retained(e));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!("Namespace cleanup: {}", errors.join(", ")))
        }
    }
}
struct CleanupDecision {
    remove_protection: bool,
    remove_namespace: bool,
}
fn cleanup_decision(isolated: bool, empty: bool) -> CleanupDecision {
    CleanupDecision {
        remove_protection: isolated || empty,
        remove_namespace: empty,
    }
}
fn ready_frame(vpn: bool) -> &'static [u8] {
    if vpn {
        b"READY\n{\"vpn\":true}\n"
    } else {
        b"READY\n{\"vpn\":false}\n"
    }
}
fn publish_ready(vpn: bool) -> Outcome<()> {
    let null = OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .map_err(err)?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(ready_frame(vpn)).map_err(err)?;
    stdout.flush().map_err(err)?;
    // Close the launcher's pipe, reserving fd 1 so later commands never reuse it.
    if unsafe { libc::dup2(null.as_raw_fd(), libc::STDOUT_FILENO) } < 0 {
        return Err(err(io::Error::last_os_error()));
    }
    Ok(())
}
fn supervise(req: Request, uid: u32, user: Account) -> Outcome<()> {
    let lock = allocation_lock(&req)?;
    let network = Network::read(&req.device, req.egress)?;
    let subnet = allocate_subnet(&rows(&["-j", "-4", "route", "show", "table", "all"])?)?;
    let mut s = Session::new()?;
    let result = (|| {
        let app = s.configure(&req, &network, subnet)?;
        s.verify(&req, &network, app)?;
        req.check()?;
        let (pid, ticks) = s.launch(&req, uid, &user)?;
        let ns = s
            .namespace
            .as_ref()
            .ok_or("Missing namespace identity")?
            .verify()?;
        s.verify(&req, &network, app)?;
        let _app = namespace_process(pid, ns, Some(ticks))
            .ok_or("Application ended before routing was ready")?;
        req.check()?;
        publish_ready(network.tunnel().is_some())?;
        drop(lock);
        loop {
            active()?;
            if s.child.as_mut().unwrap().try_wait().map_err(err)?.is_some() && s.pids()?.is_empty()
            {
                return Ok(());
            }
            s.verify(&req, &network, app)?;
            for _ in 0..10 {
                active()?;
                thread::sleep(Duration::from_millis(100));
            }
        }
    })();
    let cleanup = s.cleanup();
    match (result, cleanup) {
        (Err(a), Err(b)) => Err(format!("{a}. {b}")),
        (r, c) => r.and(c),
    }
}

fn split_clear() {
    for _ in 0..256 {
        if ip(&["-4", "rule", "del", "priority", crate::split::PRIORITY]).is_err() {
            break;
        }
    }
    let _ = ip(&["-4", "route", "flush", "table", crate::split::TABLE]);
    let _ = ip(&["-4", "route", "flush", "proto", "253"]);
}
fn split_entry(args: &[String]) -> Outcome<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("Launch through pkexec as your desktop user".into());
    }
    match args.first().map(String::as_str) {
        Some("clear") if args.len() == 1 => {
            split_clear();
            Ok(())
        }
        Some("apply") => {
            let mut values = BTreeMap::new();
            for pair in args[1..].chunks(2) {
                if pair.len() != 2
                    || !matches!(pair[0].as_str(), "--mode" | "--dev" | "--via" | "--cidrs")
                    || values.insert(pair[0].as_str(), pair[1].as_str()).is_some()
                {
                    return Err("Invalid split options".into());
                }
            }
            let mode = *values.get("--mode").ok_or("Missing split mode")?;
            let dev = device(values.get("--dev").ok_or("Missing device")?)?;
            let via = values
                .get("--via")
                .map(|v| v.parse::<Ipv4Addr>().map_err(err))
                .transpose()?;
            let cidrs = values
                .get("--cidrs")
                .ok_or("Missing destinations")?
                .split(',')
                .map(crate::split::parse_cidr)
                .collect::<Outcome<Vec<_>>>()?;
            if cidrs.is_empty() || cidrs.len() > 64 {
                return Err("Invalid destination count".into());
            }
            let plan = crate::split::plan(mode, &cidrs, dev, via)?;
            split_clear();
            for cmd in plan {
                let argv = cmd.iter().map(String::as_str).collect::<Vec<_>>();
                if let Err(e) = ip(&argv) {
                    split_clear();
                    return Err(e);
                }
            }
            Ok(())
        }
        _ => Err("Invalid split command".into()),
    }
}

/// Lets the kernel spread flows by ports too, so parallel connections use both links.
fn multipath_entry(args: &[String]) -> Outcome<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("Launch through pkexec as your desktop user".into());
    }
    if args != ["--multipath", "on"] {
        return Err("Invalid multipath command".into());
    }
    run(
        Tool::Sysctl,
        &["-q", "-w", "net.ipv4.fib_multipath_hash_policy=1"],
    )
    .map(drop)
}

pub fn entry(args: impl IntoIterator<Item = OsString>) -> Outcome<()> {
    let args = args
        .into_iter()
        .map(|a| a.into_string().map_err(|_| "Invalid UTF-8 argument".into()))
        .collect::<Outcome<Vec<_>>>()?;
    if args == ["--version"] {
        println!("route-switcher-netns {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "--user-exec") {
        return user_stage(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--split") {
        return split_entry(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--multipath") {
        return multipath_entry(&args);
    }
    let req = Request::parse(&args, now()?)?;
    if unsafe { libc::geteuid() } != 0 {
        return Err("Launch through pkexec as your desktop user".into());
    }
    let uid = desktop_uid(&std::env::var("PKEXEC_UID").map_err(|_| "Missing pkexec identity")?)?;
    let user = account(uid)?;
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        if unsafe { libc::signal(sig, interrupted as *const () as libc::sighandler_t) }
            == libc::SIG_ERR
        {
            return Err(err(io::Error::last_os_error()));
        }
    }
    unsafe {
        libc::umask(0o022);
    }
    supervise(req, uid, user)
}
