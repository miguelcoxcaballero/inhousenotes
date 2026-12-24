# The web e2e behaviours on the native app

One row for each test of `tests/v6/e2e`, with the title that `npx playwright test --list` gives (`v*` is the version).

- **Android**: `yes` if the behaviour exists in the native app, `no` with the reason if it only exists in a browser.
- **Native proof**: the native tests that must all pass, or `MISSING` with the reason. A web test is no proof.
  - `flows_x::name`, `app::name`: `native/crates/ihn-native/tests`. The real engine and UI runtime; a user who taps, writes
    and types at coordinates; the Drive mock of the web suite. No phone: Android itself is played by `driver/`.
  - `ihn-native::path::name`: a unit test of that crate.
  - `kotlin::Class.name`: `native/android/app/src/test`, in Robolectric.

`node native/tools/flows.mjs --check` compares this table with the suite; without `--check` it runs the tests named here
and writes the share that passes to `native/stress/evidence/native-flows.json` (`native.e2ePassRate`). A new web test needs
its row here, or the command fails.

## 00-boot.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| boots signed out into Welcome with v* labels and a clean console | yes | `flows_account::welcome_sign_in_home_again_and_sign_out` | the version comes from the same index.html |
| the test API exists only on localhost with ?e2e=1 | no | — | the test API is not compiled into the APK (Cargo feature `testapi`) |
| touch startup › Home initialises pull-to-refresh without a synchronous editor request | no | — | the editor is a separate wasm file on the web; on Android it is one library |
| a returning user boots to the Home skeleton, not Welcome | yes | `flows_home::a_start_shows_placeholders_and_not_welcome` |  |
| a reduced-motion preference reaches Rust at boot and when it changes | yes | `flows_account::reduced_motion_is_respected` |  |
| a pen stroke over queued background work sets no timer | yes | `flows_host::every_sample_of_the_pen_comes_while_work_waits` | down and 200 moves arrive at once; the timers are in the engine itself, so there are no host timers to count |
| every DOM op, timer, frame, idle slot and synchronous import works against the real host | yes | `flows_host::every_operation_of_the_ui_timers_and_questions_work` | without the two drag events of a mouse, which Android does not send to the app |

## 01-signin.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| web: Welcome → Google → Home, reload keeps the session, sign out removes it | yes | `flows_account::welcome_sign_in_home_again_and_sign_out` |  |
| web: a refused consent says so; an expired session asks to reconnect | yes | `flows_account::a_refused_consent_says_so_and_an_ended_session_asks_to_reconnect` |  |
| web: Google Identity Services loading late is picked up | no | — | no script of Google: sign-in is a page of the browser and an answer to the app |
| app mode: PKCE through InhouseNative.openAuthUrl and handleInhouseNativeOAuth | yes | `flows_account::welcome_sign_in_home_again_and_sign_out`, `kotlin::InputTest.signInAnswers` | PKCE in Rust; Kotlin passes the answer of the browser on |
| Android restores a grant from another app and keeps local sign-out after restart | yes | `flows_account::a_grant_of_another_inhouse_app_signs_in_and_signing_out_stays` |  |
| theme, profile menu, fullscreen and the loading overlay follow 5.18.0 | yes | `flows_account::the_profile_menu_night_mode_and_the_loading_screen` |  |
| offline: NETWORK signal, status line, probe backoff, `online` and recovery | yes | `flows_home::without_a_connection_home_stays_and_says_so`, `flows_home::a_connection_that_comes_back_in_silence_is_found` |  |
| executors: fetch, blobs, digest and deflate (host/fetch.js) | yes | `flows_host::requests_blobs_hashes_and_deflate_answer_like_the_browser` | object URLs exist only in a browser |
| executors: GIS, native bridges, files, clipboard, share, download, history (host/platform.js) | yes | `flows_files::a_file_of_the_device_is_uploaded_byte_by_byte`, `flows_share::the_owner_shares_with_a_person_and_with_a_link`, `flows_sync::the_user_gets_the_pdf_that_is_in_drive`, `flows_home::back_leaves_nested_folders_one_by_one_and_then_the_app` | files, clipboard, sharing a PDF and history through the native platform; GIS and the WebView bridge are gone |

## 02-home.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| tabs, folder zoom, breadcrumbs, back and Escape | yes | `flows_home::home_shows_recents_starred_and_shared_and_its_tabs`, `flows_home::folders_open_and_close_with_crumbs_escape_and_back` |  |
| search waits 250 ms and lists once; sync files never match | yes | `flows_home::search_waits_for_the_last_letter_and_never_finds_sync_files` |  |
| touch › signed-in Home paints recent files while the editor download is held | no | — | there is no editor download to wait for |
| touch › signed-in Home paints local files before Drive while the editor download is held | yes | `flows_home::the_cards_of_this_device_come_before_drive_answers` | there is no editor download; local cards before Drive apply |
| touch › pull-to-refresh lists once | yes | `flows_home::pulling_home_down_refreshes_it_once` |  |
| offline: cached lists, the offline line and badges from the docs flags | yes | `flows_home::without_a_connection_home_stays_and_says_so`, `flows_offline::the_badge_of_a_card_says_what_happens_to_it` |  |
| folder timeline keeps the parent, turns the lid and covers the viewport without overshoot at 390px | yes | `flows_zoom::a_folder_opens_and_closes_without_a_jump_on_a_phone` |  |
| folder timeline keeps the parent, turns the lid and covers the viewport without overshoot at 1060px | yes | `flows_zoom::a_folder_opens_and_closes_without_a_jump_on_a_tablet` |  |
| large directory formats visible dates only and preserves card targets across batches | yes | `flows_zoom::a_directory_of_three_pages_is_listed_once_and_every_card_works` |  |
| folder zoom fills the first screen and returns to a scrolled child without a jump | yes | `flows_zoom::a_folder_with_many_folders_fills_the_screen_and_comes_back_to_the_child` |  |
| Back during a folder zoom reverses the same lid and contents without jumping | yes | `flows_zoom::back_takes_the_lid_where_it_is`, `flows_home::back_while_a_folder_opens_turns_around` |  |
| a cold folder shows the first Drive results under the moving lid | yes | `flows_zoom::the_first_answer_of_drive_comes_under_the_moving_lid` |  |
| Back on a cold opening ignores the late listing from Drive | yes | `flows_home::a_folder_opened_for_the_first_time_shows_what_drive_answers_late` |  |
| a remote rename moves a folder to the front without replacing its neighbours | yes | `flows_home::a_change_in_drive_moves_only_its_own_card` |  |
| recents and files reconcile a renamed PDF, insertions and removals in a single refresh | yes | `flows_home::a_change_in_drive_moves_only_its_own_card` |  |
| signed-in startup keeps the first placeholders and skips the hidden welcome illustration | yes | `flows_home::a_start_shows_placeholders_and_not_welcome` |  |

## 03-docs.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| create, rename, card menu, copy, bin, upload | yes | `flows_files::a_new_document_goes_into_the_open_folder_and_takes_a_new_name`, `flows_files::a_star_a_colour_and_another_folder`, `flows_files::a_copy_of_a_document_that_can_only_be_read`, `flows_files::a_file_goes_to_the_bin_and_comes_back`, `flows_files::a_file_of_the_device_is_uploaded_byte_by_byte` |  |

## 03b-home-actions.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| create menu, new folder, picker, download app | yes | `flows_files::the_create_menu_and_the_folder_picker`, `flows_files::a_new_folder` | "Download app" is hidden in the app |
| offline documents and upload error dialogs | yes | `flows_files::offline_documents_and_the_report_of_an_upload_that_failed` |  |
| retention keeps a lagging PDF and concurrent edits using getAllRecords | yes | `flows_audit::what_was_opened_long_ago_goes_but_nothing_that_is_not_in_drive` |  |
| retention keeps a lagging PDF and concurrent edits using getAll | no | — | the fallback for an old browser without `getAllRecords`; the native store is SQLite |

## 04-ink.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| pen, highlighter, undo/redo and reopen | yes | `flows_ink::pen_and_highlighter_write_and_a_new_process_has_them` |  |

## 04b-erase.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| stroke and area erasers | yes | `flows_ink::the_stroke_eraser_takes_whole_lines_and_undo_brings_them_back`, `flows_ink::the_area_eraser_cuts_a_line_in_two` |  |

## 04c-select.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| lasso, move, scale, rotate, recolour, duplicate, delete, cross-page drag | yes | `flows_ink::the_lasso_selects_moves_scales_turns_colours_copies_and_deletes`, `flows_ink::a_selection_goes_to_another_page_and_back_with_undo` |  |

## 04d-pen-pressure.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| the side button erases; pen width follows pressure slightly | yes | `flows_ink::the_button_of_the_pen_erases_while_it_is_held`, `flows_pen::the_width_follows_the_pressure_a_little` |  |
| a bundled raw pen update preserves the bend before pointermove | yes | `flows_pen::the_history_of_an_event_is_drawn_in_one_frame_with_its_bend` |  |
| live pressure ink stays under the pen across tile boundaries and commits on lift (canvas) | yes | `flows_pen::live_ink_stays_under_the_pen_and_becomes_part_of_the_page` |  |
| live pressure ink stays under the pen across tile boundaries and commits on lift (no transfer API) | no | — | a fallback for browsers without `transferToImageBitmap` |
| live pressure ink stays under the pen across tile boundaries and commits on lift (context loss) | no | — | a browser can lose a canvas context; the native canvases are bitmaps of the app |
| one continuous pressure stroke keeps all 4097 samples and resets for the next contact | yes | `flows_pen::a_contact_of_4097_samples_keeps_them_all_and_the_next_starts_anew` |  |
| the canvas handles a pen release once and a missed release still reaches the document fallback | yes | `flows_pen::a_release_beside_the_page_and_one_that_never_came` |  |
| each matching raw and move sample enters the editor once without dropping move-only ink | yes | `flows_pen::every_sample_is_in_the_line_once` |  |
| hover and pan skip ink sampling but the first hover recovers a missing pen release | yes | `flows_pen::a_release_beside_the_page_and_one_that_never_came` |  |
| a relocated pen preview never exposes the previous line at the new tip | yes | `flows_pen::a_new_contact_never_shows_the_last_line_at_its_tip` |  |
| coalesced pen moves never retrace raw points with a shared timestamp | no | — | `pointerrawupdate` does not exist: a MotionEvent brings each sample once, and its history in order |
| resampled move positions stay out of pen previews and saved ink | no | — | Android resamples touch, not the stylus, and the app reads the history |
| replaying the same pen path with different pressure, tilt, target or summary position adds no chord | no | — | as above: there are no raw events that a later event repeats |

## 05-pages.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| pull-to-add, panel list, drag reorder, delete with the slider | yes | `flows_pages::pull_for_a_page_order_delete_and_go_to_one` |  |
| photo page in both fit modes; Import PDF replaces the pages | yes | `flows_pages::a_photo_becomes_a_page_in_both_fits`, `flows_pages::a_pdf_replaces_the_pages` |  |
| pressing any unloaded page activates its canvas immediately in edit mode only | yes | `flows_pages::the_first_line_on_a_page_that_was_far_away_is_kept` |  |
| the live pen surface follows the visible page before contact and survives a round trip | yes | `flows_pen::the_live_surface_is_on_the_page_that_is_seen_before_the_pen_lands` |  |
| buffered canvases rest offscreen and resume before the first visible frame | yes | `flows_pen::canvases_beside_the_screen_rest_and_are_back_before_they_are_seen` |  |
| the pen preview adapts to settled zoom without losing pressure ink or replacing the surface | yes | `flows_pen::the_live_surface_grows_with_the_zoom` |  |

## 06-images.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| paste, drop, place, transform, undo, reopen | yes | `flows_pages::images_are_pasted_dropped_undone_and_there_again` |  |

## 07-share.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| share modal: add, change and remove a person, link to anyone, copy the exact link | yes | `flows_share::the_owner_shares_with_a_person_and_with_a_link` |  |
| a reader of another account sees only the owner and no sharing controls | yes | `flows_share::a_reader_sees_the_owner_and_no_controls` |  |
| signed out: the public link opens read-only, follows the owner's next export within the poll, never sends key= | yes | `flows_share::a_public_link_opens_without_an_account_and_follows_the_owner` |  |
| signed out: an editor link shows the sign-in gate; a refused download falls back to the preview | yes | `flows_share::an_editor_link_asks_to_sign_in_and_a_bad_file_says_so` |  |

## 08-save-reopen.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| write, Home, reopen on a fresh device: the export is a v6 container with the same snapshot | yes | `app::a_document_goes_from_one_device_to_another_and_back`, `flows_sync::green_means_that_strokes_and_pdf_are_in_drive` |  |
| a PDF-background page: no source attachment, the source is rebuilt from the export and renders | yes | `flows_open::a_plain_pdf_shows_its_pages_and_takes_ink` |  |
| 412 with an unchanged head re-sends the same bytes; 412 with a new head merges and keeps the foreign copy | yes | `flows_sync::a_conflict_in_drive_merges_and_keeps_the_other_file` |  |
| an old or cut answer of Drive is never handed over as the exported PDF | yes | `flows_sync::the_user_gets_the_pdf_that_is_in_drive` |  |
| without a connection the device itself writes the exported PDF, with the last stroke | yes | `flows_sync::without_a_connection_the_phone_writes_the_pdf_itself` |  |
| a deleted sync folder is found again: the file still gets its strokes, relay and record | yes | `flows_sync::a_deleted_sync_folder_is_made_again` |  |
| export to the user: web download, Android bridge v2 and navigator.share | yes | `flows_sync::the_user_gets_the_pdf_that_is_in_drive` |  |
| green waits for both the sealed strokes and the PDF containing the last edit | yes | `flows_sync::green_means_that_strokes_and_pdf_are_in_drive` |  |
| two solo edits autosave the PDF and strokes while the editor stays open | yes | `flows_sync::green_means_that_strokes_and_pdf_are_in_drive` |  |
| pen contact retires an obsolete automatic PDF even if its assembly reply is already in transit | yes | `flows_pdf::a_new_line_drops_the_pdf_that_is_being_put_together` |  |
| pen contact retires an obsolete automatic PDF even if its paper reply is already in transit | yes | `flows_pdf::a_new_line_drops_the_pdf_whose_paper_is_on_its_way` |  |
| PDF paper is encoded off the pen thread, with the same JPEG on worker failure | no | — | a fallback for a browser whose worker cannot encode; on Android the platform encodes |
| a PDF crosses the UI as one immutable Blob and survives an ETag retry | no | — | about copies between JavaScript and wasm; the native file is written once to the disk |
| a new pen contact stops an automatic PDF blocked inside synchronous worker code | yes | `flows_pdf::a_new_line_drops_the_pdf_that_is_being_put_together` |  |
| rapid strokes keep the pending indicator stable while the journal still updates | yes | `flows_sync::quick_lines_keep_the_indicator_still` |  |
| a Drive revision arriving under the pen waits for lift (PDF) | yes | `flows_pdf::a_plain_pdf_that_arrives_under_the_pen_waits` |  |
| a Drive revision arriving under the pen waits for lift (snapshot) | yes | `flows_pdf::another_version_that_arrives_under_the_pen_waits` |  |
| a Drive revision arriving under the pen waits for lift (truncated snapshot) | yes | `flows_pdf::a_damaged_version_that_arrives_under_the_pen_is_read_again` |  |
| Android receives exact PDF slices without copying payloads into main wasm | no | — | the bridge of the WebView is gone; what the user gets is `flows_sync::the_user_gets_the_pdf_that_is_in_drive` |
| Android binary export waits for every write, ignores stale replies and never retries a failed file as base64 | no | — | as above |

## 08b-two-accounts.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| another account (reader) opens a shared PDF: the owner's unsent stroke stays the owner's and is uploaded later | yes | `flows_sync::a_reader_never_gets_what_the_owner_had_not_sent` |  |
| another account (writer) opens a shared PDF: the owner's unsent stroke stays the owner's and is uploaded later | yes | `flows_sync::another_account_never_gets_what_the_owner_had_not_sent` |  |

## 09-offline.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| offline edits and an offline document reach Drive when the connection is back | yes | `flows_offline::what_is_written_offline_reaches_drive_later`, `flows_offline::a_folder_a_document_in_it_its_name_place_and_star_without_a_connection` |  |
| reconnection during a second edit keeps the first file queued for Home | yes | `flows_offline::the_connection_comes_back_in_the_middle_of_a_line` |  |
| online Home cold start resumes edits left offline without opening the editor | yes | `flows_offline::a_start_with_a_connection_sends_what_was_left_without_opening_it` |  |
| a full Drive is not sent the same PDF again and again; it goes up once there is room | yes | `flows_offline::a_full_drive_does_not_get_the_same_pdf_again_and_again` |  |
| opening the same file takes the session away from a running Home upload | yes | `flows_offline::a_document_opens_while_home_uploads_it` |  |
| Android Back closes one layer, returns from nested folders and persists ink before leaving | yes | `flows_home::back_leaves_nested_folders_one_by_one_and_then_the_app`, `flows_sync::the_line_under_the_pen_is_kept_when_the_app_goes_away` |  |

## 09b-offline-organise.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| a folder, a document in it, its name, place and star without a connection | yes | `flows_offline::a_folder_a_document_in_it_its_name_place_and_star_without_a_connection` |  |
| colour, move, bin, restore and an upload without a connection | yes | `flows_offline::colour_move_bin_restore_and_upload_without_a_connection` |  |
| lost answers and a Drive that fails make nothing twice | yes | `flows_offline::lost_answers_and_a_failing_drive_make_nothing_twice` |  |
| what others changed meanwhile loses nothing | yes | `flows_offline::what_others_changed_meanwhile_loses_nothing` |  |
| previews seen once are there after a restart without a connection | yes | `flows_audit::previews_seen_once_are_there_without_a_connection` |  |
| two tabs without a connection send everything once | yes | `flows_offline::two_engines_of_one_phone_send_everything_once` | no tabs, but the app and its upload in the background |

## 10-exit-upload.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| close right after writing; the headless page exports; a fresh device opens it | yes | `flows_offline::the_background_engine_uploads_what_was_written_last` |  |
| Android only schedules on background with pending work, including offline Home | yes | `flows_offline::the_background_engine_uploads_what_was_written_last`, `kotlin::SyncTest.oneRequestUntilAWorkerReads` |  |
| Android preserves a stroke on visibilitychange before blur or pen-up | yes | `flows_sync::the_line_under_the_pen_is_kept_when_the_app_goes_away` |  |
| Android preserves a stroke on pagehide before blur or pen-up | yes | `flows_sync::the_line_under_the_pen_is_kept_when_the_app_goes_away` |  |
| installed Android sync entry › the original worker URL gets the lean shell and leaves Home intact offline | no | — | an address of the service worker; the native worker has no page |

## 11-two-devices.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| (a) two devices over P2P: live ink, concurrent strokes and erases converge, presence connected | yes | MISSING | WebRTC is on work/webrtc and comes after the first native APK; meanwhile everything goes through Drive (rows below) |
| (b) relay only, and a viewer of another account that never writes or connects | yes | `flows_sync::people_see_each_other_and_a_reader_writes_nothing` |  |
| (c) one device offline, both edit, back online → converge | yes | `flows_sync::two_devices_write_apart_and_meet` |  |
| (d) two tabs of one context: instant tab delivery, the net lock moves to tab 2 when tab 1 closes | yes | `flows_live::alone_the_journal_is_sent_and_a_second_window_goes_on` | two engines of one phone instead of tabs |
| (e) a Drive-side rename reaches the open document and stays | yes | `flows_sync::a_new_name_given_elsewhere_reaches_the_open_document` |  |
| two solo editors discover concurrent work on the first save without P2P | yes | `flows_relay::two_open_editors_find_each_other_on_their_first_save` |  |
| both editors confirm the second shared PDF and a fresh reader gets every stroke from that PDF alone | yes | `flows_relay::both_editors_turn_green_and_the_pdf_alone_has_everything` |  |
| a passive editor sees the first shared stroke without waiting for the solo poll | yes | `flows_relay::who_only_looks_sees_the_first_line_soon` |  |
| a solo commit sends the journal without broadcasting save status, then a second tab gets the next edit | yes | `flows_live::alone_the_journal_is_sent_and_a_second_window_goes_on` |  |
| solo ink skips broadcasts and a second tab sees the in-progress stroke from its first point | yes | `flows_live::a_line_is_seen_from_its_first_point_by_whoever_comes` |  |
| a tab requesting a full document during contact gets one snapshot with the new ink after lift | yes | `flows_live::a_whole_copy_is_sent_once_after_the_lift` |  |
| a remote append on dense paper paints only the new stroke, undo restores the old pixels | yes | `flows_live::a_line_from_elsewhere_is_painted_alone_on_a_dense_page` |  |
| finishing a local stroke keeps ink that arrived during contact visible on the same page | yes | `flows_live::ink_that_arrives_under_the_pen_stays_when_the_pen_lifts` |  |
| receiving a full copy while writing waits for a pause and keeps the local stroke | yes | `flows_live::a_whole_document_arrives_while_the_pen_writes` |  |
| receiving a large batch while writing waits for a pause and keeps the local stroke | yes | `flows_live::a_large_batch_arrives_while_the_pen_writes` |  |
| a passive editor receives ink during uninterrupted handwriting without P2P (shared editor) | yes | `flows_relay::who_looks_sees_ink_while_the_other_never_pauses` |  |
| a passive editor receives ink during uninterrupted handwriting without P2P (returning owner) | yes | `flows_relay::the_second_device_of_the_owner_sees_ink_while_the_first_never_pauses` |  |
| two writers starting in the same millisecond keep independent live lines | yes | `flows_live::two_writers_of_one_millisecond_keep_their_lines_apart` |  |
| a late InkEnd removes the live overlay when the committed stroke arrived first | yes | `flows_live::the_end_comes_late_and_the_begin_comes_twice` |  |
| repeating a live header mid-stroke does not erase the line or lose the next point | yes | `flows_live::the_end_comes_late_and_the_begin_comes_twice` |  |
| a lift before the next animation frame sends every remaining point before InkEnd | yes | `flows_live::a_lift_sends_the_last_points_before_the_end` |  |
| late readers get all 4097 samples in order without repainting the stationary pen | yes | `flows_live::whoever_comes_late_gets_4097_points_and_the_writer_paints_nothing` |  |

## 12-open-v5.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| every 5.x fixture opens with the document 5.18.0 imported | yes | `flows_open::every_file_of_the_old_app_opens_with_all_it_has` |  |
| large Keywords are parsed in the export worker; the main instance does not hold the legacy JSON | no | — | the memory of a wasm instance never shrinks; a native thread gives it back |
| a later 5.x revision is merged: R1 wins and its deletions apply | yes | `flows_open::a_file_that_the_old_app_or_another_program_changed` |  |
| a plain PDF replacing an open document keeps it and records the recovered copy | yes | `flows_open::a_file_that_the_old_app_or_another_program_changed` |  |
| a PDF over the 64 MB safety limit fails like 5.18.0 | yes | `flows_open::files_that_cannot_be_opened_say_so` |  |

## 13-migrate.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| background-worker: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_that_the_background_worker_had_open` | from the profile that the WebView app left |
| local-doc: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_made_without_a_connection` | from the profile that the WebView app left |
| local-folder: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_folder_made_without_a_connection` | from the profile that the WebView app left |
| offline-dirty: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_changed_without_a_connection` | from the profile that the WebView app left |
| pending-exit: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_left_before_its_upload` | from the profile that the WebView app left |
| recoveries: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_with_a_recovery_copy` | from the profile that the WebView app left |
| recovery-conflict: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_with_a_copy_in_conflict` | from the profile that the WebView app left |
| stroke-ops-pending: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_with_lines_in_the_journal_alone` | from the profile that the WebView app left |
| xor-packed: migrated, sealed, readable on a fresh device, then the 5.x data is deleted | yes | `flows_migrate::a_notebook_with_packed_lines` | from the profile that the WebView app left |
| a crash in the middle of the migration resumes to the same result | yes | `flows_migrate::a_process_killed_in_the_middle_goes_on_at_the_next_start` |  |
| a 5.x page still open keeps writing: its strokes are migrated before the 5.x data is deleted | no | — | Android ends the old app before it installs the new one |
| a deletion blocked by an open 5.x connection is retried at the next boot | no | — | as above: no page of the old app can hold the database |

## 14-updater.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| app mode: offer 1.0.28 → 1.0.29, Update stays in the native bridge, progress 50 % | yes | `kotlin::UpdaterTest.offerLaterAndManual`, `kotlin::UpdaterTest.installation` | Compose dialogs, compared with those of the web by `UpdaterTest.likeTheWebOn…` |
| app mode: both profile menus get the updater settings entry | yes | `flows_account::both_menus_open_the_settings_of_the_updates` |  |
| web: no updater, no settings entry, the APP button stays | no | — | about the web without the app |
| release watcher: a newer published version reloads exactly once | no | — | the web looks for a new version of the page; the app updates as an APK |
| release watcher: the running version and an open editor never reload | no | — | the web looks for a new version of the page; the app updates as an APK |
| release check yields when a document opens during a worker update | no | — | the web looks for a new version of the page; the app updates as an APK |

## 14b-sw-upgrade.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| an open 5.19.0 page with its service worker upgrades into v6 | no | — | service worker; the update of the app itself is 13-migrate and 18 |

## 14c-shell-launch.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| installed Home and Android sync start locally while explicit reload still checks the network | no | — | service worker |

## 14d-shell-delta.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| a shell upgrade reuses only verified assets and keeps the previous shell on a mixed deployment | no | — | service worker |

## 15-soon.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| Diary and Agenda answer "Soon" and nothing else (390px) | yes | `flows_account::diary_and_agenda_answer_soon_on_a_phone` |  |
| Diary and Agenda answer "Soon" and nothing else (1280px) | yes | `flows_account::diary_and_agenda_answer_soon` |  |
| a second tap restarts the 1.8 s and the toast node is reused | yes | `flows_account::diary_and_agenda_answer_soon` |  |

## 15b-soon-scan.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| Scan answers "Soon" and nothing else (390px) | yes | `flows_account::scan_answers_soon_on_a_phone` |  |
| Scan answers "Soon" and nothing else (1280px) | yes | `flows_account::scan_answers_soon` |  |

## 16-timeline.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| captures coalesce within 5 minutes and start a new entry after them | yes | `flows_versions::versions_come_by_themselves_and_join_within_five_minutes` |  |
| imported 5.x history: list, preview with highlights, restore with the slider | yes | `flows_versions::an_old_version_is_shown_with_its_changes_and_restored` |  |
| a second device sees the same entries | yes | `flows_versions::another_device_has_the_same_versions` |  |
| history waits through short handwriting pauses while each stroke commits locally | yes | `flows_versions::a_version_waits_for_a_pause_and_long_histories_are_read_once` |  |
| a burst of ink on a long timeline scans history only once after the last lift | yes | `flows_versions::a_version_waits_for_a_pause_and_long_histories_are_read_once` |  |
| dense history ignores a late digest after a new edit | yes | `flows_versions::a_version_interrupted_at_any_moment_has_each_line_once` | the test cannot hold the digest back as the web test does: it interrupts at eleven moments around it |
| dense history ignores a late digest after pagehide | yes | `flows_versions::a_version_interrupted_at_any_moment_has_each_line_once` | the test cannot hold the digest back as the web test does: it interrupts at eleven moments around it |
| a manual milestone clears the older autosave throttle for the next stroke | yes | `flows_versions::a_dense_document_keeps_its_history_and_a_milestone_starts_a_new_one` |  |
| dense history planning survives a delayed worker reply and edit | yes | `flows_versions::a_new_line_while_the_thread_of_the_versions_answers_late` |  |
| dense history planning survives a delayed worker reply and pagehide | yes | `flows_versions::the_app_goes_away_while_the_thread_of_the_versions_hangs` |  |
| dense history planning survives a delayed worker reply and timeout | yes | `flows_versions::the_thread_of_the_versions_never_answers` |  |
| long editing sessions keep automatic history off the pen thread after coalescing | yes | `flows_versions::a_long_session_stores_differences` |  |
| a fresh pen contact interrupts a blocked history worker and saves both strokes | yes | `flows_versions::a_new_line_while_the_thread_of_the_versions_hangs_for_good` |  |

## 17-open-pdf.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| documents of ink and images open without pdf.js, 5.x and v6 containers | yes | `flows_open::every_file_of_the_old_app_opens_with_all_it_has` |  |
| an imported PDF shows its pages; pdf.js draws them | yes | `flows_open::a_plain_pdf_shows_its_pages_and_takes_ink` | PdfRenderer instead of pdf.js |
| files the reader leaves to pdf.js: encrypted, damaged, not a PDF, too large | yes | `flows_audit::encrypted_and_damaged_files_open_or_say_why`, `flows_open::files_that_cannot_be_opened_say_so` |  |
| a document opens and is drawn when the reader worker cannot run | no | — | a browser can fail to load the worker; the native reader is a thread of the app |
| a document opens and is drawn when the reader worker never answers | no | — | as above |

## 17-sync-audit.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| reopening with strokes written offline over a newer PDF of another device is not called saved | yes | `flows_audit::lines_written_offline_over_a_newer_pdf_are_not_called_saved` |  |
| a page chunk that is cut never costs Drive a stroke | yes | `flows_audit::a_page_that_is_cut_on_this_device_costs_no_line` |  |
| a page chunk that is missing never costs Drive a stroke | yes | `flows_audit::a_page_that_is_missing_on_this_device_costs_no_line` |  |
| both tabs of a browser turn green, and a visible tab syncs while the first one is hidden | no | — | a hidden tab beside a visible one; Android has one window of the app (`singleTask`) |
| an image pasted on one device reaches the other and stays in the PDF | yes | `flows_relay::an_image_pasted_here_is_there_and_in_the_pdf` |  |
| an image that is lost on the device does not keep the strokes out of a PDF of 5.x | yes | `flows_audit::an_image_lost_on_this_device_does_not_hold_the_lines_back` |  |

## 18-mixed-versions.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| two devices, one on the last release, write at the same time | yes | `flows_mixed::the_phone_and_the_last_web_release_write_at_the_same_time` |  |
| strokes that the last release wrote offline join a newer PDF of the other one | yes | `flows_mixed::lines_of_the_last_web_release_written_offline_join_the_pdf_of_the_phone` |  |
| strokes that the new release wrote offline join a newer PDF of the other one | yes | `flows_mixed::lines_of_the_phone_written_offline_join_the_pdf_of_the_last_web_release` |  |
| two tabs of one browser, one still on the last release | no | — | one process: the two versions of the app never run at once |
| unsent strokes of the last release are kept and sent by the other version | yes | `flows_migrate::a_notebook_of_6_x_changed_without_a_connection` |  |
| unsent strokes of this release are kept and sent by the other version | no | — | Android does not install an older version over a newer one |

## 19-touch-areas.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| 1280x800 › no touch area covers another control | yes | `flows_touch::on_a_tablet_lying_down` |  |
| 800x1280 › no touch area covers another control | yes | `flows_touch::on_a_tablet_standing` |  |
| 412x915 › no touch area covers another control | yes | `flows_touch::on_a_big_phone` |  |
| 360x800 › no touch area covers another control | yes | `flows_touch::on_a_small_phone` |  |

## 20-companion.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| connecting a model: a bad key is refused, a good one lists the models that see | yes | `flows_companion::a_bad_key_is_refused_and_a_good_one_lists_the_models_that_see` |  |
| Claude: the key goes in its header and the picture as an image block | yes | `flows_companion::claude_gets_the_key_in_its_header_and_the_picture_as_a_block` |  |
| after a pause it answers in a lighter ink that never enters the notebook | yes | `flows_companion::the_answer_comes_after_a_pause_in_a_lighter_ink_and_stays_out_of_the_notebook` |  |
| the eraser rubs a phrase out, a new answer replaces the old one, an empty one keeps it | yes | `flows_companion::the_eraser_rubs_a_phrase_out_and_an_empty_answer_keeps_the_rest` |  |
| writing again calls the question off; a refused key or no credit is said once | yes | `flows_companion::writing_again_calls_the_question_off_and_no_credit_is_said_once` |  |
| with the switch off it only answers when asked, and an unconnected companion never calls | yes | `flows_companion::with_the_switch_off_it_answers_only_when_asked` |  |
| formulas in LaTeX are written by hand, also when the model forgets to double its backslashes | yes | `flows_companion::formulas_are_written_by_hand_in_two_dimensions` |  |
| the panel at the top right listens, shows the words, answers on the page and goes on listening | yes | `flows_companion::it_listens_shows_the_words_answers_on_the_page_and_goes_on_listening` |  |
| the microphone stays on until they turn it off: silences, answers, typing, another tab, a lost connection | yes | `flows_companion::it_listens_shows_the_words_answers_on_the_page_and_goes_on_listening` |  |
| it says that it listens only when the microphone is open, and asks for it first | yes | `flows_companion::it_listens_shows_the_words_answers_on_the_page_and_goes_on_listening` |  |
| the popup can be read at night | yes | `flows_companion::the_popup_can_be_read_at_night` |  |
| it can be typed to; a failed question comes back; a refused microphone and a browser without one | yes | `flows_companion::a_failed_question_comes_back_to_the_line` |  |
| allowed to read Drive, it finds a file, looks at its pages and only ever reads | yes | `flows_companion::allowed_to_read_drive_it_looks_at_files_and_opens_one_beside_the_notebook` |  |
| a drawing with values moves under the pen, a finger or by itself, and a cover opens; nothing is saved | yes | `flows_companion::a_drawing_with_values_moves_and_a_cover_opens_and_nothing_is_saved` |  |
| a file of Drive opens beside the notebook, and the notes over its pages are never saved | yes | `flows_companion::allowed_to_read_drive_it_looks_at_files_and_opens_one_beside_the_notebook` |  |
| the bar shares the room between the file and the notebook, a button changes sides, and both are remembered | yes | `flows_companion::the_bar_shares_the_room_and_the_button_changes_sides_and_both_stay` |  |
| the conversation belongs to the notebook: closed and opened again, it goes on | yes | `flows_companion::the_conversation_belongs_to_the_notebook` |  |
| it looks at any page of the notebook by itself and keeps its own exercise word for word | yes | `flows_companion::it_looks_at_any_page_and_keeps_its_exercise_word_for_word` |  |
| on a phone the file goes below the notebook; one that cannot be read says so | yes | `flows_companion::on_a_phone_the_file_goes_below_and_a_broken_one_says_so` |  |

## 21-phone-mode-button.spec.mjs

| Web test | Android | Native test | Why |
|---|---|---|---|
| the whole Read/Edit button reacts on a phone | yes | `flows_companion::with_the_switch_off_it_answers_only_when_asked` |  |

## internal-canvas.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| canvas.js replays thumbnails like 5.18.0 | yes | `kotlin::SceneTest.thumbnails` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |
| canvas.js replays ink-pen like 5.18.0 | yes | `kotlin::SceneTest.inkPen` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |
| canvas.js replays ink-highlighter like 5.18.0 | yes | `kotlin::SceneTest.inkHighlighter` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |
| canvas.js replays page-preview like 5.18.0 | yes | `kotlin::SceneTest.pagePreview` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |
| canvas.js replays scroll-preview like 5.18.0 | yes | `kotlin::SceneTest.scrollPreview` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |
| canvas.js replays dense-page-erase like 5.18.0 | yes | `kotlin::SceneTest.densePageErase` | the same commands on the canvases of the app, compared with the pictures of host/canvas.js |

## internal-doc.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| doc.selftest: a v6 container opens through the shared link, and a reload restores the same state locally | yes | `flows_open::a_document_that_was_open_is_there_at_once` |  |
| host/pdf.js: every op, and the limits | yes | `flows_host::the_reader_of_pdfs_answers_like_the_one_of_the_web` |  |
| a viewer gets the read-only banner; a broken container fails the open with 5.18.0's message | yes | `flows_share::a_reader_sees_the_owner_and_no_controls`, `flows_open::files_that_cannot_be_opened_say_so` |  |
| a new document takes a reserved Drive id, is writable at once and survives a reload before it exists in Drive | yes | `flows_open::a_new_document_survives_before_drive_has_it` |  |

## internal-editor-view.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| rows, active canvases, zoom resync, read/edit and pull-to-add | yes | `flows_view::canvases_follow_the_zoom_and_the_end_pulls_a_page` |  |
| standard density › 300% zoom gives one backing pixel per screen pixel | yes | `flows_view::at_300_percent_a_pixel_of_the_canvas_is_a_pixel_of_the_screen` |  |
| adjacent dense pages both finish painting and keep their ink after a zoom | yes | `flows_view::two_dense_pages_keep_their_ink_in_every_frame_of_a_zoom` |  |
| scroll previews retain ink from both ends of a dense draw list | yes | `flows_view::previews_have_the_ink_of_a_dense_page_and_follow_the_pen_and_undo` |  |
| handwriting extends one scroll thumbnail, undo rebuilds the exact ink | yes | `flows_view::previews_have_the_ink_of_a_dense_page_and_follow_the_pen_and_undo` |  |

## internal-peer.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| peer.selftest: loopback RTC connection through the executor | yes | MISSING | as 11 (a) |
| peer.selftest: BroadcastChannel echo between two tabs | yes | `flows_live::alone_the_journal_is_sent_and_a_second_window_goes_on` |  |

## internal-store.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| read-only document scans enqueue one batch and preserve result order on older WebViews | no | — | the fallback for an old browser; the native store is SQLite |
| aborting after the journal metadata write rolls back ink, sequence and PDF flag | yes | `ihn-native::store::tests::a_transaction_is_all_or_nothing_and_survives_a_restart` |  |
| transactions, the frozen schema, locks and the actor slot against the real host | yes | `flows_host::transactions_locks_and_the_schema_are_those_of_the_web` |  |
| an open blocked for 1.5 s or longer than the timeout is the degraded signal; reopen recovers | no | — | another page can hold IndexedDB; SQLite belongs to one process, and a damaged file is `store::tests` |
| each tab holds its own actor slot and a closed tab frees it | yes | `flows_host::each_engine_has_its_own_actor_and_leaves_it_when_it_ends` |  |
| read-only dump of the 5.x storage fixtures › background-worker: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_that_the_background_worker_had_open` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › local-doc: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_made_without_a_connection` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › local-folder: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_folder_made_without_a_connection` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › offline-dirty: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_changed_without_a_connection` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › pending-exit: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_left_before_its_upload` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › recoveries: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_with_a_recovery_copy` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › recovery-conflict: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_with_a_copy_in_conflict` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › stroke-ops-pending: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_with_lines_in_the_journal_alone` | the native reader of a Chromium profile; the old files stay as they are |
| read-only dump of the 5.x storage fixtures › xor-packed: every record, unchanged databases, stable fingerprint | yes | `flows_migrate::a_notebook_with_packed_lines` | the native reader of a Chromium profile; the old files stay as they are |

## zz-split-profile.spec.mjs

| Web test | Android | Native proof | Why, or what differs |
|---|---|---|---|
| signed out: Welcome | no | — | records which functions the start needs, to split the wasm |
| signed in: Home with a library, its tabs, then idle | no | — | records which functions the start needs, to split the wasm |
| production build, signed out: Welcome | no | — | records which functions the start needs, to split the wasm |
| production build, signed in: Home with a library, then idle | no | — | records which functions the start needs, to split the wasm |
| touch startup › production Home and first refresh | no | — | records which functions the start needs, to split the wasm |
